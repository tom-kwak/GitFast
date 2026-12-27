use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gf_core::event::CommandId;
use gf_core::model::RepoId;
use gf_core::{CommandEvent, CommandPhase, CoreEvent, EventBus, GfError, Result};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{GitCommand, Progress};

/// Flags added to every invocation so output is stable and parseable no
/// matter what the user's git config says.
const BASE_ARGS: &[&str] = &[
    "--no-pager",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=false",
];

/// The language git's messages are asked for (`LANGUAGE`). git ships no
/// `en` catalog, so gettext falls back to the untranslated English text.
pub const GIT_MESSAGE_LANGUAGE: &str = "en";

/// Captured result of a finished git process.
#[derive(Debug, Clone)]
pub struct GitOutput {
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// `None` if the process was terminated by a signal.
    pub exit_code: Option<i32>,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }

    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Per-call controls for a long-running command.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Kills the git process when cancelled; the call returns
    /// [`GfError::Cancelled`].
    pub cancel: Option<CancellationToken>,
    /// Receives parsed progress lines. Commands only report progress when
    /// given `--progress` (git suppresses it when stderr is not a TTY).
    pub progress: Option<mpsc::UnboundedSender<Progress>>,
    /// Stop as soon as stdout has this line (without its newline): git is
    /// stopped and the run counts as a success, with stdout read so far
    /// (the line included). For long listings searched for one entry.
    pub stop_at: Option<Vec<u8>>,
    /// Most stdout bytes to read: past it git is stopped and the call
    /// returns [`GfError::OutputTooLarge`], so a huge output never sits in
    /// memory whole.
    pub max_stdout: Option<usize>,
    /// Read at most this many lines, each cut to a length: git is stopped
    /// at the limit and the run counts as a success. For listings that may
    /// be endless or have endless lines (`git grep` in minified files).
    pub line_limit: Option<LineLimit>,
    /// With `line_limit`: receives the kept lines as they are read, whole
    /// lines only (their separators included). Stdout holds them all too.
    pub lines: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

/// See [`RunOptions::line_limit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineLimit {
    /// Lines to read; the run stops once this many ended.
    pub lines: usize,
    /// Bytes kept of each line (its newline not counted); the rest of a
    /// longer line is dropped as it streams in.
    pub line_bytes: usize,
    /// The byte ending a line: `\n`, or `\0` for `-z` output.
    pub separator: u8,
}

/// Keeps the first [`LineLimit::lines`] lines of a stream, each cut to
/// [`LineLimit::line_bytes`].
#[derive(Debug)]
struct LineCapper {
    limit: LineLimit,
    /// Lines ended so far.
    lines: usize,
    /// Bytes of the current line seen so far (kept or not).
    current: usize,
}

impl LineCapper {
    fn new(limit: LineLimit) -> Self {
        Self {
            limit,
            lines: 0,
            current: 0,
        }
    }

    /// Appends what to keep of `chunk` to `out`; `true` once the line
    /// limit is reached (the rest of `chunk` is dropped).
    fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> bool {
        if self.lines >= self.limit.lines {
            return true;
        }
        let sep = self.limit.separator;
        for part in chunk.split_inclusive(|&b| b == sep) {
            let (body, ends) = match part.split_last() {
                Some((&last, body)) if last == sep => (body, true),
                _ => (part, false),
            };
            let room = self.limit.line_bytes.saturating_sub(self.current);
            out.extend_from_slice(&body[..body.len().min(room)]);
            self.current += body.len();
            if ends {
                out.push(sep);
                self.current = 0;
                self.lines += 1;
                if self.lines >= self.limit.lines {
                    return true;
                }
            }
        }
        false
    }
}

/// Why the stdout reader stopped before git ended.
#[derive(Debug, Clone, Copy)]
enum Stop {
    /// `RunOptions::stop_at` was read.
    Found,
    /// Past `RunOptions::max_stdout`.
    Overflow(usize),
}

/// Whether `buf` has `line` as a whole line, looking only at what came
/// after `from` (minus a line's length, for a line split across reads).
fn has_line(buf: &[u8], line: &[u8], from: usize) -> bool {
    let start = from.saturating_sub(line.len() + 1);
    let mut i = start;
    while let Some(off) = buf[i..].windows(line.len()).position(|w| w == line) {
        let at = i + off;
        let end = at + line.len();
        let starts = at == 0 || buf[at - 1] == b'\n';
        if starts && buf.get(end) == Some(&b'\n') {
            return true;
        }
        i = at + 1;
    }
    false
}

/// Spawns git processes. Cheap to clone; clones share the command id counter
/// and event bus.
#[derive(Debug, Clone)]
pub struct GitRunner {
    git: PathBuf,
    env: Vec<(OsString, OsString)>,
    clear_env: bool,
    bus: Option<EventBus>,
    next_id: Arc<AtomicU64>,
}

impl Default for GitRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl GitRunner {
    /// Uses `git` from `PATH`.
    pub fn new() -> Self {
        Self {
            git: PathBuf::from("git"),
            env: Vec::new(),
            clear_env: false,
            bus: None,
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Uses a specific git executable (user setting, bundled git, ...).
    pub fn with_git_path(mut self, git: impl Into<PathBuf>) -> Self {
        self.git = git.into();
        self
    }

    /// Publishes started/output/finished events for every command.
    pub fn with_event_bus(mut self, bus: EventBus) -> Self {
        self.bus = Some(bus);
        self
    }

    /// Environment variables added to every command.
    pub fn with_env<K, V>(mut self, env: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.env
            .extend(env.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// Start every command from an empty environment plus [`Self::with_env`]
    /// variables. Used by tests to isolate from the developer's git config.
    pub fn with_cleared_env(mut self) -> Self {
        self.clear_env = true;
        self
    }

    /// The git executable this runner starts.
    pub fn git_executable(&self) -> &std::path::Path {
        &self.git
    }

    pub async fn run(&self, cmd: &GitCommand) -> Result<GitOutput> {
        self.run_with(cmd, RunOptions::default()).await
    }

    pub async fn run_with(&self, cmd: &GitCommand, opts: RunOptions) -> Result<GitOutput> {
        self.run_filtered(cmd, opts, None).await
    }

    /// Keep only matching object IDs from a rev-list, up to the given count.
    pub(crate) async fn run_oid_prefix(
        &self,
        cmd: &GitCommand,
        opts: RunOptions,
        prefix: String,
        limit: usize,
    ) -> Result<GitOutput> {
        self.run_filtered(cmd, opts, Some((prefix, limit))).await
    }

    async fn run_filtered(
        &self,
        cmd: &GitCommand,
        opts: RunOptions,
        oid_prefix: Option<(String, usize)>,
    ) -> Result<GitOutput> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        self.emit(
            id,
            cmd,
            CommandPhase::Started {
                argv: std::iter::once("git".to_owned())
                    .chain(cmd.args.iter().map(|a| a.to_string_lossy().into_owned()))
                    .collect(),
                read_only: cmd.read_only,
            },
        );
        tracing::debug!(id, cmd = %cmd.display(), "git start");

        let result = self.execute(id, cmd, opts, oid_prefix).await;

        let exit_code = result.as_ref().ok().and_then(|o| o.exit_code);
        self.emit(
            id,
            cmd,
            CommandPhase::Finished {
                exit_code,
                duration: started.elapsed(),
            },
        );
        tracing::debug!(id, ?exit_code, elapsed = ?started.elapsed(), "git end");

        let output = result?;
        if output.success() || cmd.allow_failure {
            Ok(output)
        } else {
            Err(GfError::GitCommand {
                argv: cmd
                    .args
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                exit_code: output.exit_code,
                stderr: output.stderr.trim().to_owned(),
            })
        }
    }

    async fn execute(
        &self,
        id: CommandId,
        cmd: &GitCommand,
        opts: RunOptions,
        oid_prefix: Option<(String, usize)>,
    ) -> Result<GitOutput> {
        let mut process = Command::new(&self.git);
        if self.clear_env {
            process.env_clear();
        }
        process
            // Before the runner's and command's own: those may set it.
            .env("PATH", gf_core::tool_path())
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(cmd.env.iter().map(|(k, v)| (k, v)))
            // Never block on an interactive prompt; auth goes through askpass.
            .env("GIT_TERMINAL_PROMPT", "0")
            // git's messages in English, whatever the user's locale: gf reads
            // stderr to tell a rejected push or a login failure apart
            // (gf-app `git_actions`), and a translated git would say it in
            // words gf does not know. Only the messages: LC_CTYPE (paths,
            // commit text) stays the user's.
            .env("LANGUAGE", GIT_MESSAGE_LANGUAGE)
            .args(BASE_ARGS)
            .args(cmd.read_only.then_some("--no-optional-locks"))
            .args(&cmd.args)
            .stdin(if cmd.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &cmd.cwd {
            process.current_dir(cwd);
        }
        #[cfg(windows)]
        process.creation_flags(gf_core::tool_path::CREATE_NO_WINDOW);

        let mut child = process.spawn().map_err(|e| match e.kind() {
            // Starting in a folder that is gone fails as if git were (Unix),
            // or with a kind of its own (Windows).
            _ if let Some(cwd) = cmd.cwd.as_ref().filter(|cwd| !cwd.is_dir()) => {
                GfError::Other(format!("folder not found: {}", cwd.display()))
            }
            std::io::ErrorKind::NotFound => {
                GfError::Other(format!("git executable not found: {}", self.git.display()))
            }
            _ => GfError::from(e),
        })?;

        if let (Some(data), Some(mut stdin)) = (cmd.stdin.clone(), child.stdin.take()) {
            tokio::spawn(async move {
                // A write error means git exited early; its exit code reports why.
                let _ = stdin.write_all(&data).await;
            });
        }

        // Fires when `opts.stop_at` was read or stdout passed
        // `opts.max_stdout` (never otherwise).
        let (found_tx, found_rx) = tokio::sync::oneshot::channel::<Stop>();
        let stdout_task = {
            let mut pipe = child
                .stdout
                .take()
                .ok_or_else(|| GfError::Other("no stdout".into()))?;
            let echo = cmd.echo_stdout.then(|| self.line_sink(id, cmd, false));
            let stop_at = opts.stop_at.clone().filter(|l| !l.is_empty());
            let max_stdout = opts.max_stdout;
            let line_limit = opts.line_limit;
            let lines_to = opts.lines;
            tokio::spawn(async move {
                let mut buf = Vec::new();
                if let Some(limit) = line_limit {
                    let mut capper = LineCapper::new(limit);
                    let mut chunk = [0u8; 16 * 1024];
                    let mut sent = 0;
                    loop {
                        let n = pipe.read(&mut chunk).await?;
                        if n == 0 {
                            break;
                        }
                        let from = buf.len();
                        let full = capper.feed(&chunk[..n], &mut buf);
                        if let Some(tx) = &lines_to
                            && let Some(last) =
                                buf[from..].iter().rposition(|&b| b == limit.separator)
                        {
                            let end = from + last + 1;
                            // Nobody listening is fine: stdout has it all.
                            let _ = tx.send(buf[sent..end].to_vec());
                            sent = end;
                        }
                        if full {
                            let _ = found_tx.send(Stop::Found);
                            break;
                        }
                    }
                    return Ok((buf, None));
                }
                if let Some((prefix, limit)) = oid_prefix {
                    let mut pipe = BufReader::new(pipe);
                    let mut line = Vec::new();
                    let mut count = 0;
                    while pipe.read_until(b'\n', &mut line).await? != 0 {
                        if line.starts_with(prefix.as_bytes()) {
                            buf.extend_from_slice(&line);
                            count += 1;
                            if count == limit {
                                let _ = found_tx.send(Stop::Found);
                                break;
                            }
                        }
                        line.clear();
                    }
                    return Ok((buf, None));
                }
                let mut found = Some(found_tx);
                let mut chunk = [0u8; 16 * 1024];
                let mut lines = LineSplitter::default();
                loop {
                    let n = pipe.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    let from = buf.len();
                    if let Some(max) = max_stdout
                        && from + n > max
                    {
                        if let Some(tx) = found.take() {
                            let _ = tx.send(Stop::Overflow(max));
                        }
                        // Git may exit before the stop is seen: the
                        // result says it too.
                        return Ok((buf, Some(max)));
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(sink) = &echo {
                        lines.feed(&chunk[..n], sink);
                    }
                    if let Some(line) = &stop_at
                        && has_line(&buf, line, from)
                    {
                        if let Some(tx) = found.take() {
                            let _ = tx.send(Stop::Found);
                        }
                        break;
                    }
                }
                if let Some(sink) = &echo {
                    lines.finish(sink);
                }
                Ok::<_, std::io::Error>((buf, None))
            })
        };

        let stderr_task = {
            let mut pipe = child
                .stderr
                .take()
                .ok_or_else(|| GfError::Other("no stderr".into()))?;
            let sink = self.line_sink(id, cmd, true);
            let progress = opts.progress;
            tokio::spawn(async move {
                let mut text = String::new();
                let mut chunk = [0u8; 4096];
                let mut lines = LineSplitter::default();
                // Progress redraws go to the progress channel only, so the
                // command log and error text are not flooded with them.
                let mut handle = |line: String| match Progress::parse(&line) {
                    Some(p) => {
                        if let Some(tx) = &progress {
                            let _ = tx.send(p);
                        }
                    }
                    None => {
                        text.push_str(&line);
                        text.push('\n');
                        sink(line);
                    }
                };
                loop {
                    let n = pipe.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    lines.feed(&chunk[..n], &mut handle);
                }
                lines.finish(&mut handle);
                Ok::<_, std::io::Error>(text)
            })
        };

        let cancel = opts.cancel.unwrap_or_default();
        let found = async {
            match found_rx.await {
                Ok(stop) => stop,
                // The reader ended without stopping early: wait for git instead.
                Err(_) => std::future::pending().await,
            }
        };
        // `biased`: once the line is read, git may die of the closed pipe
        // at any moment; the found line must win over that exit.
        let status = tokio::select! {
            biased;
            stop = found => {
                let _ = child.kill().await;
                stderr_task.abort();
                if let Stop::Overflow(limit) = stop {
                    stdout_task.abort();
                    return Err(GfError::OutputTooLarge { limit });
                }
                return Ok(GitOutput {
                    stdout: join(stdout_task).await?.0,
                    stderr: String::new(),
                    exit_code: Some(0),
                });
            }
            status = child.wait() => status?,
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                // Grandchildren (hooks, aliases) may still hold the pipes open;
                // stop reading instead of waiting for them.
                stdout_task.abort();
                stderr_task.abort();
                return Err(GfError::Cancelled);
            }
        };

        let (stdout, overflow) = join(stdout_task).await?;
        if let Some(limit) = overflow {
            stderr_task.abort();
            return Err(GfError::OutputTooLarge { limit });
        }
        let stderr = join(stderr_task).await?;
        Ok(GitOutput {
            stdout,
            stderr,
            exit_code: status.code(),
        })
    }

    /// Reports an operation done in-process (by gix) like a command, so the
    /// command log lists every change made on the user's behalf. `argv`
    /// starts with the tool, e.g. `["gix", "branch", "x"]`.
    pub fn report_in_process(
        &self,
        repo: Option<RepoId>,
        argv: Vec<String>,
        lines: &[String],
        exit_code: i32,
        duration: Duration,
    ) {
        let Some(bus) = &self.bus else {
            return;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let send = |phase| bus.publish(CoreEvent::Command(CommandEvent { id, repo, phase }));
        send(CommandPhase::Started {
            argv,
            read_only: false,
        });
        for line in lines {
            send(CommandPhase::Output {
                line: line.clone(),
                is_stderr: exit_code != 0,
            });
        }
        send(CommandPhase::Finished {
            exit_code: Some(exit_code),
            duration,
        });
    }

    fn emit(&self, id: CommandId, cmd: &GitCommand, phase: CommandPhase) {
        if let Some(bus) = &self.bus {
            bus.publish(CoreEvent::Command(CommandEvent {
                id,
                repo: cmd.repo,
                phase,
            }));
        }
    }

    /// Returns a closure that forwards one output line to the event bus.
    fn line_sink(
        &self,
        id: CommandId,
        cmd: &GitCommand,
        is_stderr: bool,
    ) -> impl Fn(String) + Send + 'static {
        let bus = self.bus.clone();
        let repo = cmd.repo;
        move |line: String| {
            if let Some(bus) = &bus {
                bus.publish(CoreEvent::Command(CommandEvent {
                    id,
                    repo,
                    phase: CommandPhase::Output { line, is_stderr },
                }));
            }
        }
    }
}

async fn join<T>(task: tokio::task::JoinHandle<std::io::Result<T>>) -> Result<T> {
    task.await
        .map_err(|e| GfError::Other(format!("output reader failed: {e}")))?
        .map_err(GfError::from)
}

/// Splits a byte stream into lines on `\n` and `\r` (git redraws progress
/// with `\r`). Empty segments are dropped.
#[derive(Debug, Default)]
struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(String)) {
        for &b in bytes {
            if b == b'\n' || b == b'\r' {
                self.flush(&mut emit);
            } else {
                self.pending.push(b);
            }
        }
    }

    fn finish(&mut self, mut emit: impl FnMut(String)) {
        self.flush(&mut emit);
    }

    fn flush(&mut self, emit: &mut impl FnMut(String)) {
        if !self.pending.is_empty() {
            emit(String::from_utf8_lossy(&self.pending).into_owned());
            self.pending.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_found_only_whole_and_also_when_split_across_reads() {
        let buf = b"aaa\nabc\nxabcx\nabcd\n";
        assert!(has_line(buf, b"abc", 0));
        assert!(!has_line(b"xabc\nabcd\n", b"abc", 0), "not a whole line");
        assert!(!has_line(b"abc", b"abc", 0), "no newline yet: may continue");
        // The line ends in the newest read; `from` is where that read began.
        let buf = b"0123\nab";
        let mut more = buf.to_vec();
        more.extend_from_slice(b"c\n");
        assert!(has_line(&more, b"abc", buf.len()), "split across reads");
        assert!(
            !has_line(b"abc\nzzzz\n", b"abc", 9),
            "only new data is searched"
        );
    }

    #[test]
    fn line_capper_cuts_long_lines_and_stops_at_the_limit() {
        let mut capper = LineCapper::new(LineLimit {
            lines: 3,
            line_bytes: 4,
            separator: b'\n',
        });
        let mut out = Vec::new();
        assert!(!capper.feed(b"ab\nabcdef", &mut out));
        // The long line goes on in the next read: still cut at 4 bytes.
        assert!(!capper.feed(b"ghij\nxy", &mut out));
        assert!(capper.feed(b"z\nnot read\n", &mut out));
        assert_eq!(out, b"ab\nabcd\nxyz\n");
        assert!(capper.feed(b"more\n", &mut out), "stays stopped");
        assert_eq!(out, b"ab\nabcd\nxyz\n");

        let mut capper = LineCapper::new(LineLimit {
            lines: 2,
            line_bytes: 8,
            separator: 0,
        });
        let mut out = Vec::new();
        assert!(capper.feed(b"a\nb\0c\0d\0", &mut out));
        assert_eq!(out, b"a\nb\0c\0", "a newline inside a -z record is kept");
    }

    #[test]
    fn splits_on_cr_and_lf_across_chunks() {
        let mut out = Vec::new();
        let mut s = LineSplitter::default();
        s.feed(b"Receiving 10%\rRecei", |l| out.push(l));
        s.feed(b"ving 20%\r\nDone", |l| out.push(l));
        s.finish(|l| out.push(l));
        assert_eq!(out, ["Receiving 10%", "Receiving 20%", "Done"]);
    }
}
