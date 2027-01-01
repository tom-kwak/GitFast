//! Agent sessions gf did not see: started in another terminal or in the
//! agent's own app. They are found in the files the agents keep of their
//! conversations, which are read and never changed.
//!
//! The agents do not document these files, so whatever does not read as
//! expected is left out. What they looked like when this was written
//! (Claude Code 2.1, Codex 0.179, Copilot CLI):
//!
//! - Claude Code: `projects/<folder it ran in>/<session>.jsonl`, the title
//!   repeated towards the end of the file.
//! - Codex: `sessions/<y>/<m>/<d>/rollout-<time>-<session>.jsonl`, the
//!   folder in the first line, titles in `session_index.jsonl`.
//! - Copilot: `session-state/<session>/workspace.yaml` beside the
//!   `events.jsonl` of the conversation.
//! - Antigravity CLI 1.6: `history.jsonl`, a line for each prompt typed with
//!   its folder and conversation; those that are left are
//!   `conversations/<session>.db`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::history::Record;
use crate::install::Target;
use crate::provider::{Provider, valid_session};
use crate::title;

/// Sessions listed per folder of Claude Code's, the latest first: more
/// than a menu shows.
const PER_FOLDER: Limits = Limits {
    kept: 30,
    looked: 500,
};
/// Sessions listed of an agent that keeps those of all folders together,
/// the latest first.
const PER_AGENT: Limits = Limits {
    kept: 500,
    looked: 2000,
};
/// How far into a conversation its folder and first prompt are looked for.
/// Attached files come before them at times (250 KB was seen).
const HEAD: u64 = 1024 * 1024;
/// How far from its end the title is looked for. Claude Code repeats it at
/// least every 34 KB as seen.
const TAIL: u64 = 128 * 1024;
/// How much of Antigravity's list of prompts is read, from its end.
const HISTORY: u64 = 8 * 1024 * 1024;
/// Claude Code cuts longer folder names and adds a hash.
const FOLDER_NAME_MAX: usize = 200;

/// Where a search ends.
#[derive(Clone, Copy)]
struct Limits {
    /// Sessions that can be continued.
    kept: usize,
    /// Conversations looked at for them: scripts may leave any number of
    /// their own (`claude -p`) in between.
    looked: usize,
}

/// How the caller wants a session listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// As one found here.
    Listed,
    /// gf has it already, and asks what became of it: it does not count
    /// towards the limits.
    Known,
    /// Not at all.
    Skipped,
}

/// What was read of each conversation, so the next scan reads only those
/// that changed since.
#[derive(Debug, Default)]
pub struct Cache {
    read: HashMap<PathBuf, Known>,
}

#[derive(Debug, Clone)]
struct Known {
    modified: SystemTime,
    len: u64,
    record: Option<Record>,
}

/// A conversation's file, before it is read.
struct Found {
    path: PathBuf,
    session: String,
    want: Want,
    modified: SystemTime,
    len: u64,
}

impl Found {
    fn new(path: PathBuf, session: &str, want: Want) -> Option<Self> {
        if want == Want::Skipped {
            return None;
        }
        let meta = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
        Some(Self {
            session: session.to_owned(),
            want,
            modified: last_used(&path)?,
            len: meta.len(),
            path,
        })
    }

    fn record(&self, provider: &Provider, cwd: PathBuf, title: Option<String>) -> Record {
        Record {
            agent: provider.key.to_owned(),
            session: self.session.clone(),
            title: title.unwrap_or_default(),
            titled: false,
            cwd,
            transcript: Some(self.path.clone()),
            used: self
                .modified
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            seen: 0,
            role: None,
            usage: None,
        }
    }
}

/// The sessions the agents of `targets` ran in `folders` or below them.
/// `want` says how to take each (agent key, session).
///
/// Reads files: not for the UI thread.
pub fn scan(
    targets: &[Target],
    folders: &[PathBuf],
    want: impl Fn(&str, &str) -> Want,
    cache: &mut Cache,
) -> Vec<Record> {
    let folders: HashSet<&PathBuf> = folders.iter().collect();
    let before = std::mem::take(&mut cache.read);
    let mut scan = Scan {
        want: &want,
        before,
        after: HashMap::new(),
    };
    let mut found = Vec::new();
    for target in targets {
        let provider = target.provider;
        let read = match provider.key {
            "claude" => scan.claude(target, &folders),
            "codex" => scan.codex(target),
            "copilot" => scan.copilot(target),
            "antigravity" => scan.antigravity(target),
            _ => continue,
        };
        // No such folder: the agent never ran here. One that cannot be read
        // is one agent less on the list.
        found.extend(read.unwrap_or_default());
    }
    cache.read = scan.after;
    found.retain(|r| folders.iter().any(|f| r.cwd.starts_with(f)));
    found
}

struct Scan<'a> {
    want: &'a dyn Fn(&str, &str) -> Want,
    before: HashMap<PathBuf, Known>,
    after: HashMap<PathBuf, Known>,
}

impl Scan<'_> {
    fn want(&self, provider: &Provider, session: &str) -> Want {
        if valid_session(session) {
            (self.want)(provider.key, session)
        } else {
            Want::Skipped
        }
    }

    /// What `read` makes of the conversations `found`, up to `limits`.
    /// Those `read` leaves out only count as looked at.
    fn up_to(
        &mut self,
        limits: Limits,
        found: impl IntoIterator<Item = Found>,
        mut read: impl FnMut(&mut Self, &Found) -> Option<Record>,
    ) -> Vec<Record> {
        let Limits {
            mut kept,
            mut looked,
        } = limits;
        let mut records = Vec::new();
        for f in found {
            let counts = f.want == Want::Listed;
            if counts {
                looked -= 1;
            }
            if let Some(record) = read(self, &f) {
                records.push(record);
                if counts {
                    kept -= 1;
                }
            }
            if kept == 0 || looked == 0 {
                break;
            }
        }
        records
    }

    /// What `read` makes of the file, unless it did not change since.
    fn cached(
        &mut self,
        found: &Found,
        read: impl FnOnce(&Found) -> Option<Record>,
    ) -> Option<Record> {
        let entry = self
            .before
            .remove(&found.path)
            .filter(|r| r.modified == found.modified && r.len == found.len)
            .unwrap_or_else(|| Known {
                modified: found.modified,
                len: found.len,
                record: read(found),
            });
        let record = entry.record.clone();
        self.after.insert(found.path.clone(), entry);
        record
    }

    fn claude(&mut self, target: &Target, folders: &HashSet<&PathBuf>) -> io::Result<Vec<Record>> {
        let names: HashSet<String> = folders.iter().map(|f| claude_folder(f)).collect();
        let mut records = Vec::new();
        for dir in entries(&target.home().join("projects"))? {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !names.iter().any(|root| may_be_below(name, root)) {
                continue;
            }
            let files = entries(&dir).unwrap_or_default();
            let mut found: Vec<Found> = files
                .into_iter()
                .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
                .filter_map(|p| {
                    let session = p.file_stem()?.to_str()?.to_owned();
                    let want = self.want(target.provider, &session);
                    Found::new(p, &session, want)
                })
                .collect();
            known_then_latest(&mut found);
            records.extend(self.up_to(PER_FOLDER, found, |scan, f| {
                scan.cached(f, |f| read_claude(target.provider, f, name))
            }));
        }
        Ok(records)
    }

    fn codex(&mut self, target: &Target) -> io::Result<Vec<Record>> {
        let titles = codex_titles(&target.home().join("session_index.jsonl"));
        // The days' folders, the latest first, each read when it is reached.
        let below = |dir: PathBuf| latest_first(&dir).unwrap_or_default();
        let want = self.want;
        let found = latest_first(&target.home().join("sessions"))?
            .into_iter()
            .flat_map(below)
            .flat_map(below)
            .flat_map(below)
            .filter_map(|path| {
                let session = rollout_session(&path).filter(|s| valid_session(s))?;
                let want = want(target.provider.key, &session);
                Found::new(path, &session, want)
            });
        Ok(self.up_to(PER_AGENT, found, |scan, f| {
            let mut record = scan.cached(f, |f| read_codex(target.provider, f))?;
            if let Some(title) = titles.get(&f.session) {
                record.title.clone_from(title);
                record.titled = true;
            }
            Some(record)
        }))
    }

    fn copilot(&mut self, target: &Target) -> io::Result<Vec<Record>> {
        let mut found: Vec<Found> = entries(&target.home().join("session-state"))?
            .into_iter()
            .filter_map(|dir| {
                let session = dir.file_name()?.to_str()?;
                // Without events there is no conversation to go back to.
                let want = self.want(target.provider, session);
                Found::new(dir.join("events.jsonl"), session, want)
            })
            .collect();
        known_then_latest(&mut found);
        Ok(self.up_to(PER_AGENT, found, |_, f| read_copilot(target.provider, f)))
    }

    fn antigravity(&mut self, target: &Target) -> io::Result<Vec<Record>> {
        let home = target.home();
        let mut prompts = antigravity_prompts(&home.join("history.jsonl"))?;
        let mut found: Vec<Found> = prompts
            .keys()
            .filter_map(|session| {
                let want = self.want(target.provider, session);
                let file = home.join("conversations").join(format!("{session}.db"));
                Found::new(file, session, want)
            })
            .collect();
        known_then_latest(&mut found);
        Ok(self.up_to(PER_AGENT, found, |_, f| {
            let (cwd, prompt) = prompts.remove(&f.session)?;
            Some(f.record(target.provider, cwd, Some(prompt)))
        }))
    }
}

fn entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(fs::read_dir(dir)?.flatten().map(|e| e.path()).collect())
}

/// What is in `dir`, by name, the last first (names start with the date).
fn latest_first(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = entries(dir)?;
    paths.sort_unstable_by(|a, b| b.cmp(a));
    Ok(paths)
}

/// The order to look in: those gf asks about, before a limit ends the
/// search, then the latest first.
fn known_then_latest(found: &mut [Found]) {
    found.sort_by_key(|f| (f.want != Want::Known, std::cmp::Reverse(f.modified)));
}

/// The lines in the first [`HEAD`] bytes of a file that read as `T`.
fn head<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<impl Iterator<Item = T>> {
    let mut file = BufReader::new(File::open(path)?.take(HEAD));
    let mut line = Vec::new();
    Ok(std::iter::from_fn(move || {
        loop {
            line.clear();
            if file.read_until(b'\n', &mut line).ok()? == 0 {
                return None;
            }
            if let Ok(value) = serde_json::from_slice(&line) {
                return Some(value);
            }
        }
    }))
}

/// The lines in the last [`TAIL`] bytes of a file that read as `T`.
fn tail<T: for<'de> Deserialize<'de>>(found: &Found) -> io::Result<Vec<T>> {
    let mut file = File::open(&found.path)?;
    file.seek(SeekFrom::Start(found.len.saturating_sub(TAIL)))?;
    let mut text = Vec::new();
    file.take(TAIL).read_to_end(&mut text)?;
    Ok(text
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

/// What a message says: text, or parts of which some are.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Parts(Vec<Part>),
}

#[derive(Debug, Deserialize)]
struct Part {
    text: Option<String>,
}

impl Content {
    /// The prompt in it as a name; none in what the agent added itself.
    fn prompt(&self) -> Option<String> {
        let name = |text: &str| {
            title::from_prompt(text).filter(|line| !line.starts_with("# AGENTS.md instructions"))
        };
        match self {
            Self::Text(text) => name(text),
            Self::Parts(parts) => parts.iter().find_map(|p| name(p.text.as_deref()?)),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Said {
    content: Option<Content>,
}

/// A line of Claude Code's conversations.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    cwd: Option<PathBuf>,
    entrypoint: Option<String>,
    #[serde(default)]
    is_meta: bool,
    #[serde(default)]
    is_sidechain: bool,
    message: Option<Said>,
    ai_title: Option<String>,
    custom_title: Option<String>,
}

/// The name Claude Code gives the folder of the sessions run in `cwd`: each
/// UTF-16 unit but ASCII letters and digits becomes `-`.
fn claude_folder(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => char::from(b),
            _ => '-',
        })
        .collect()
}

/// Whether the sessions in Claude Code's folder `name` may have run in or
/// below the folder it would call `root`. `-` stands for many characters,
/// so the conversations have the last word.
fn may_be_below(name: &str, root: &str) -> bool {
    let root = &root[..root.len().min(FOLDER_NAME_MAX)];
    name.get(..root.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(root))
}

/// Whether Claude Code keeps the sessions run in `cwd` in its folder `name`.
fn is_claude_folder(name: &str, cwd: &Path) -> bool {
    let whole = claude_folder(cwd);
    if whole.len() > FOLDER_NAME_MAX {
        may_be_below(name, &whole)
    } else {
        whole.eq_ignore_ascii_case(name)
    }
}

fn read_claude(provider: &Provider, found: &Found, folder: &str) -> Option<Record> {
    // `claude --resume` finds a session only from the folder it is kept
    // under, which an agent that moved to another worktree is not in.
    let home = |line: &ClaudeLine| line.cwd.clone().filter(|cwd| is_claude_folder(folder, cwd));
    let (mut cwd, mut prompt) = (None, None);
    for line in head::<ClaudeLine>(&found.path).ok()? {
        // Run by a program (`claude -p`), or a subagent's.
        if line.is_sidechain
            || line
                .entrypoint
                .as_deref()
                .is_some_and(|e| e.starts_with("sdk"))
        {
            return None;
        }
        cwd = cwd.or_else(|| home(&line));
        if prompt.is_none() && line.kind.as_deref() == Some("user") && !line.is_meta {
            prompt = line.message.and_then(|m| m.content?.prompt());
        }
        if cwd.is_some() && prompt.is_some() {
            break;
        }
    }
    let (mut ai, mut custom) = (None, None);
    for line in tail::<ClaudeLine>(found).ok()? {
        cwd = cwd.or_else(|| home(&line));
        ai = line.ai_title.or(ai);
        custom = line.custom_title.or(custom);
    }
    let own = [custom, ai]
        .into_iter()
        .flatten()
        .find_map(|t| title::clip(&t));
    named(provider, found, cwd?, own, prompt)
}

/// The record of a session with the agent's own title, else named by its
/// first prompt. One read whole that has neither never got a prompt.
fn named(
    provider: &Provider,
    found: &Found,
    cwd: PathBuf,
    own: Option<String>,
    prompt: Option<String>,
) -> Option<Record> {
    if own.is_none() && prompt.is_none() && found.len <= HEAD {
        return None;
    }
    let titled = own.is_some();
    Some(Record {
        titled,
        ..found.record(provider, cwd, own.or(prompt))
    })
}

/// The session a rollout file is of: `rollout-<time>-<uuid>.jsonl`.
fn rollout_session(path: &Path) -> Option<String> {
    const UUID: usize = 36;
    let name = path.file_name()?.to_str()?;
    let name = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let id = name.get(name.len().checked_sub(UUID)?..)?;
    Some(id.to_owned())
}

/// A line of Codex's conversations.
#[derive(Debug, Deserialize)]
struct CodexLine {
    payload: CodexPayload,
}

#[derive(Debug, Deserialize)]
struct CodexPayload {
    // Of the first line.
    cwd: Option<PathBuf>,
    /// Text, or an object for a subagent.
    source: Option<serde_json::Value>,
    thread_source: Option<String>,
    // Of a message.
    role: Option<String>,
    content: Option<Content>,
}

fn read_codex(provider: &Provider, found: &Found) -> Option<Record> {
    let mut lines = head::<CodexLine>(&found.path).ok()?;
    let first = lines.next()?.payload;
    // Run by a program (`codex exec`), or a subagent's.
    let by_user = first
        .source
        .is_none_or(|s| s.as_str().is_some_and(|s| s != "exec"))
        && first.thread_source.is_none_or(|s| s == "user");
    if !by_user {
        return None;
    }
    let prompt = lines
        .filter(|l| l.payload.role.as_deref() == Some("user"))
        .find_map(|l| l.payload.content?.prompt());
    named(provider, found, first.cwd?, None, prompt)
}

/// Codex's titles by session; a later line renames.
fn codex_titles(index: &Path) -> HashMap<String, String> {
    #[derive(Deserialize)]
    struct Line {
        id: String,
        thread_name: String,
    }
    let text = fs::read(index).unwrap_or_default();
    text.split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Line>(line).ok())
        .filter_map(|l| Some((l.id, title::clip(&l.thread_name)?)))
        .collect()
}

/// The file whose loss is the loss of `session`, by the `transcript` its
/// hook names. Antigravity keeps a log of a conversation it deleted.
pub fn conversation(provider: &Provider, session: &str, transcript: PathBuf) -> PathBuf {
    if provider.key != "antigravity" {
        return transcript;
    }
    // `<home>/brain/<session>/.system_generated/logs/transcript_full.jsonl`
    transcript
        .ancestors()
        .find(|dir| dir.ends_with("brain"))
        .and_then(Path::parent)
        .map(|home| home.join("conversations").join(format!("{session}.db")))
        .unwrap_or(transcript)
}

/// When the conversation in `file` last went on. Antigravity's database is
/// written when it is closed, not while it is open: its log tells better.
pub fn last_used(file: &Path) -> Option<SystemTime> {
    let modified = |path: &Path| fs::metadata(path).ok()?.modified().ok();
    let of_log = || {
        let session = file.file_stem()?;
        let home = file.parent()?.parent()?;
        let logs = home
            .join("brain")
            .join(session)
            .join(".system_generated/logs");
        modified(&logs.join("transcript_full.jsonl"))
    };
    match file.extension() {
        Some(kind) if kind == "db" => of_log().or_else(|| modified(file)),
        _ => modified(file),
    }
}

/// The folder and first prompt of the conversations in Antigravity's list of
/// what was typed. Those of `agy -p` and of subagents are not in it.
fn antigravity_prompts(history: &Path) -> io::Result<HashMap<String, (PathBuf, String)>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Line {
        display: String,
        workspace: PathBuf,
        conversation_id: String,
    }
    let mut file = File::open(history)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(HISTORY)))?;
    let mut text = Vec::new();
    file.take(HISTORY).read_to_end(&mut text)?;
    let mut prompts = HashMap::new();
    for line in text.split(|b| *b == b'\n') {
        // The first line may be cut, and some name no conversation.
        if let Ok(line) = serde_json::from_slice::<Line>(line)
            && valid_session(&line.conversation_id)
            && let Some(prompt) = title::from_prompt(&line.display)
        {
            prompts
                .entry(line.conversation_id)
                .or_insert((line.workspace, prompt));
        }
    }
    Ok(prompts)
}

fn read_copilot(provider: &Provider, found: &Found) -> Option<Record> {
    let about = fs::read_to_string(found.path.with_file_name("workspace.yaml")).ok()?;
    let field = |key: &str| {
        about
            .lines()
            .find_map(|l| yaml_text(l.strip_prefix(key)?.strip_prefix(':')?))
    };
    let own = field("name").and_then(|name| title::clip(&name));
    let titled = own.is_some();
    Some(Record {
        titled,
        ..found.record(provider, field("cwd")?.into(), own)
    })
}

/// The text of a YAML value on one line; `None` for other values.
fn yaml_text(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(quoted) = value.strip_prefix('\'') {
        return Some(quoted.strip_suffix('\'')?.replace("''", "'"));
    }
    if value.starts_with('"') {
        // The escapes the two share are those that names have.
        return serde_json::from_str(value).ok();
    }
    (!value.is_empty() && !value.starts_with(['|', '>', '&', '*', '!', '{', '[']))
        .then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install;
    use crate::provider::ALL;
    use serde_json::json;

    const ID: &str = "01a22a05-0d6b-71c1-be77-e2da330fd724";

    struct Fixture {
        home: tempfile::TempDir,
        cache: Cache,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                home: tempfile::tempdir().expect("home"),
                cache: Cache::default(),
            }
        }

        fn write(&self, path: &str, lines: &[serde_json::Value]) -> PathBuf {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            self.write_text(path, &text)
        }

        fn write_text(&self, path: &str, text: &str) -> PathBuf {
            let path = self.home.path().join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            fs::write(&path, text).expect("file");
            path
        }

        fn scan(&mut self, folder: &str) -> Vec<(String, String, bool)> {
            self.scan_for(folder, |_, _| Want::Listed)
        }

        fn scan_for(
            &mut self,
            folder: &str,
            want: impl Fn(&str, &str) -> Want,
        ) -> Vec<(String, String, bool)> {
            let targets: Vec<_> = ALL
                .into_iter()
                .filter_map(|p| install::target(p, self.home.path(), |_| None))
                .collect();
            let mut found = scan(&targets, &[folder.into()], want, &mut self.cache);
            found.sort_by(|a, b| (&a.agent, &a.session).cmp(&(&b.agent, &b.session)));
            found
                .into_iter()
                .map(|r| (r.session, r.title, r.titled))
                .collect()
        }
    }

    fn entry(session: &str, title: &str, titled: bool) -> (String, String, bool) {
        (session.to_owned(), title.to_owned(), titled)
    }

    fn user(cwd: &str, text: &str) -> serde_json::Value {
        json!({"type": "user", "cwd": cwd, "entrypoint": "cli", "message": {"role": "user", "content": text}})
    }

    #[test]
    fn nothing_is_found_where_no_agent_ran() {
        assert!(Fixture::new().scan("/w/app").is_empty());
    }

    #[test]
    fn claude_sessions_are_found_by_their_folder() {
        let mut f = Fixture::new();
        f.write(
            ".claude/projects/-w-app/titled.jsonl",
            &[
                json!({"type": "mode"}),
                user("/w/app", "fix the login"),
                json!({"type": "ai-title", "aiTitle": "Old"}),
                json!({"type": "ai-title", "aiTitle": "Fix login"}),
            ],
        );
        f.write(
            ".claude/projects/-w-app/renamed.jsonl",
            &[
                user("/w/app", "x"),
                json!({"type": "custom-title", "customTitle": "Mine"}),
                json!({"type": "ai-title", "aiTitle": "Its"}),
            ],
        );
        f.write(
            ".claude/projects/-w-app-src/below.jsonl",
            &[
                user("/w/app/src", "<command-name>/model"),
                user("/w/app/src", "look here\nmore"),
            ],
        );
        // `/w/app-src` has the same name as `/w/app/src`, `/w/apple` the
        // same start.
        f.write(
            ".claude/projects/-w-app-src/beside.jsonl",
            &[user("/w/app-src", "x")],
        );
        f.write(
            ".claude/projects/-w-apple/other.jsonl",
            &[user("/w/apple", "x")],
        );
        assert_eq!(
            f.scan("/w/app"),
            [
                entry("below", "look here", false),
                entry("renamed", "Mine", true),
                entry("titled", "Fix login", true),
            ]
        );
    }

    #[test]
    fn claude_sessions_nobody_talked_in_are_left_out() {
        let mut f = Fixture::new();
        let dir = ".claude/projects/-w-app";
        f.write(&format!("{dir}/empty.jsonl"), &[json!({"type": "mode"})]);
        f.write(
            &format!("{dir}/cleared.jsonl"),
            &[user("/w/app", "<command-name>/clear")],
        );
        let mut run = user("/w/app", "x");
        run["entrypoint"] = "sdk-cli".into();
        f.write(&format!("{dir}/program.jsonl"), &[run]);
        let mut sub = user("/w/app", "x");
        sub["isSidechain"] = true.into();
        f.write(&format!("{dir}/subagent.jsonl"), &[sub]);
        f.write(&format!("{dir}/not an id.jsonl"), &[user("/w/app", "x")]);
        f.write_text(&format!("{dir}/broken.jsonl"), "{\"type\": \n\u{0}");
        assert!(f.scan("/w/app").is_empty());
    }

    #[test]
    fn a_claude_session_goes_on_from_the_folder_it_is_kept_under() {
        let mut f = Fixture::new();
        // It moved into a worktree, and is kept under that since.
        f.write(
            ".claude/projects/-w-app-tree/moved.jsonl",
            &[user("/w/app", "start"), user("/w/app/tree", "go on")],
        );
        assert_eq!(f.scan("/w/app/tree"), [entry("moved", "start", false)]);
    }

    #[test]
    fn claude_names_folders_by_letters_and_digits_only() {
        for (cwd, name) in [
            ("/Users/me/my.app_1", "-Users-me-my-app-1"),
            ("/w/가나", "-w---"),
            ("C:\\w\\app", "C--w-app"),
        ] {
            assert_eq!(claude_folder(Path::new(cwd)), name);
            assert!(is_claude_folder(name, Path::new(cwd)));
        }
        let long = format!("/{}", "a".repeat(300));
        let cut = format!("-{}-1x2y3z", "a".repeat(199));
        assert!(is_claude_folder(&cut, Path::new(&long)));
        assert!(!is_claude_folder("-w", Path::new(&long)));
    }

    fn rollout(id: &str) -> String {
        format!(".codex/sessions/2026/12/22/rollout-2026-12-22T10-15-03-{id}.jsonl")
    }

    fn meta(source: &serde_json::Value) -> serde_json::Value {
        json!({"type": "session_meta", "payload": {"id": ID, "cwd": "/w/app", "source": source}})
    }

    fn says(text: &str) -> serde_json::Value {
        json!({"type": "response_item", "payload": {
            "type": "message", "role": "user", "content": [{"type": "input_text", "text": text}],
        }})
    }

    #[test]
    fn codex_sessions_are_found_and_take_the_title_of_its_index() {
        let mut f = Fixture::new();
        f.write(
            &rollout(ID),
            &[
                meta(&json!("vscode")),
                says("# AGENTS.md instructions for /w/app"),
                says("<environment_context>"),
                says("fix the login"),
            ],
        );
        assert_eq!(f.scan("/w/app"), [entry(ID, "fix the login", false)]);
        assert!(f.scan("/w/other").is_empty());
        // The conversation did not change, its title did.
        f.write(
            ".codex/session_index.jsonl",
            &[
                json!({"id": ID, "thread_name": "Old"}),
                json!({"id": ID, "thread_name": "Fix login"}),
            ],
        );
        assert_eq!(f.scan("/w/app"), [entry(ID, "Fix login", true)]);
    }

    #[test]
    fn codex_sessions_nobody_talked_in_are_left_out() {
        for lines in [
            vec![meta(&json!("cli"))],
            vec![meta(&json!("exec")), says("x")],
            vec![meta(&json!({"subagent": "review"})), says("x")],
        ] {
            let mut f = Fixture::new();
            f.write(&rollout(ID), &lines);
            assert!(f.scan("/w/app").is_empty(), "{lines:?}");
        }
    }

    #[test]
    fn copilot_sessions_are_found_by_their_workspace_file() {
        let mut f = Fixture::new();
        let state = ".copilot/session-state";
        for (id, name) in [
            ("a", "name: Fix login"),
            ("b", "name: 'It''s broken'"),
            ("c", "name: \"a: b\""),
            ("d", "name: |-"),
        ] {
            f.write_text(
                &format!("{state}/{id}/workspace.yaml"),
                &format!("id: {id}\ncwd: /w/app\n{name}\n"),
            );
            f.write(&format!("{state}/{id}/events.jsonl"), &[json!({})]);
        }
        // Never talked in.
        f.write_text(&format!("{state}/e/workspace.yaml"), "cwd: /w/app\n");
        assert_eq!(
            f.scan("/w/app"),
            [
                entry("a", "Fix login", true),
                entry("b", "It's broken", true),
                entry("c", "a: b", true),
                entry("d", "", false),
            ]
        );
    }

    #[test]
    fn antigravity_sessions_are_found_in_its_list_of_prompts() {
        let mut f = Fixture::new();
        let home = ".gemini/antigravity-cli";
        let line = |id: &str, folder: &str, text: &str| json!({"display": text, "timestamp": 1, "workspace": folder, "conversationId": id});
        f.write(
            &format!("{home}/history.jsonl"),
            &[
                json!({"display": "fix login", "timestamp": 1, "workspace": "/w/app"}),
                line("a", "/w/app", "/model"),
                line("a", "/w/app", "fix login"),
                line("a", "/w/app", "and test it"),
                line("b", "/w/other", "elsewhere"),
                line("deleted", "/w/app", "gone"),
                line("../x", "/w/app", "no id"),
                line("only-commands", "/w/app", "/exit"),
            ],
        );
        for id in ["a", "b", "only-commands"] {
            f.write_text(&format!("{home}/conversations/{id}.db"), "x");
        }
        assert_eq!(f.scan("/w/app"), [entry("a", "fix login", false)]);

        // Open, only its log is written to; deleted, only the log stays.
        let home = f.home.path().join(home);
        let db = home.join("conversations/a.db");
        set_idle(&db, 3600);
        assert!(
            last_used(&db)
                .expect("time")
                .elapsed()
                .expect("past")
                .as_secs()
                >= 3600
        );
        let log = home.join("brain/a/.system_generated/logs/transcript_full.jsonl");
        fs::create_dir_all(log.parent().expect("parent")).expect("dirs");
        fs::write(&log, "{}").expect("log");
        assert!(
            last_used(&db)
                .expect("time")
                .elapsed()
                .expect("past")
                .as_secs()
                < 3600
        );
        let agy = &crate::provider::ANTIGRAVITY;
        assert_eq!(conversation(agy, "a", log.clone()), db);
        assert_eq!(
            conversation(&crate::provider::CLAUDE, "a", log.clone()),
            log
        );
    }

    /// Makes `path` last changed `idle` seconds ago.
    fn set_idle(path: &Path, idle: u64) {
        File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(SystemTime::now() - std::time::Duration::from_secs(idle)))
            .expect("set time");
    }

    #[test]
    fn unwanted_sessions_do_not_take_the_place_of_others() {
        let mut f = Fixture::new();
        for i in 0..PER_FOLDER.kept + 5 {
            f.write(
                &format!(".claude/projects/-w-app/s{i}.jsonl"),
                &[user("/w/app", "x")],
            );
        }
        assert_eq!(f.scan("/w/app").len(), PER_FOLDER.kept);
        let left = f.scan_for("/w/app", |_, id| {
            if id.ends_with('3') {
                Want::Listed
            } else {
                Want::Skipped
            }
        });
        assert_eq!(left.len(), 4, "s3, s13, s23, s33");
    }

    #[test]
    fn sessions_gf_has_are_read_beside_the_others() {
        let mut f = Fixture::new();
        for i in 0..PER_FOLDER.kept + 5 {
            let path = f.write(
                &format!(".claude/projects/-w-app/s{i}.jsonl"),
                &[user("/w/app", "x")],
            );
            set_idle(&path, i as u64);
        }
        // The oldest two are gf's: listed too, and the others still full.
        let ours = [PER_FOLDER.kept + 3, PER_FOLDER.kept + 4].map(|i| format!("s{i}"));
        let found = f.scan_for("/w/app", |_, id| {
            if ours.iter().any(|o| o == id) {
                Want::Known
            } else {
                Want::Listed
            }
        });
        assert_eq!(found.len(), PER_FOLDER.kept + 2);
        for id in &ours {
            assert!(found.iter().any(|(s, ..)| s == id), "{id}");
        }
    }

    #[test]
    fn runs_by_programs_do_not_take_the_place_of_the_users_sessions() {
        let mut f = Fixture::new();
        let mine = f.write(
            ".claude/projects/-w-app/mine.jsonl",
            &[user("/w/app", "mine")],
        );
        set_idle(&mine, 3600);
        let mut run = user("/w/app", "x");
        run["entrypoint"] = "sdk-cli".into();
        for i in 0..PER_FOLDER.kept + 5 {
            f.write(
                &format!(".claude/projects/-w-app/run{i}.jsonl"),
                std::slice::from_ref(&run),
            );
        }
        // Codex: by the date in the names.
        f.write(
            &format!(".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{ID}.jsonl"),
            &[meta(&json!("cli")), says("mine too")],
        );
        for i in 0..PER_AGENT.kept + 5 {
            let id = format!("01a22a05-0d6b-71c1-be77-{i:012}");
            f.write(&rollout(&id), &[meta(&json!("exec")), says("x")]);
        }
        assert_eq!(
            f.scan("/w/app"),
            [entry("mine", "mine", false), entry(ID, "mine too", false)]
        );
    }

    #[test]
    fn a_search_ends_among_any_number_of_runs() {
        let mut scan = Scan {
            want: &|_, _| Want::Listed,
            before: HashMap::new(),
            after: HashMap::new(),
        };
        let limits = Limits { kept: 2, looked: 5 };
        let found = || {
            std::iter::repeat_with(|| Found {
                path: PathBuf::new(),
                session: "s".into(),
                want: Want::Listed,
                modified: UNIX_EPOCH,
                len: 0,
            })
        };
        let mut read = 0;
        let none = scan.up_to(limits, found(), |_, _| {
            read += 1;
            None
        });
        assert_eq!((none.len(), read), (0, 5));
        let provider = crate::provider::find("claude").expect("provider");
        let two = scan.up_to(limits, found(), |_, f| {
            Some(f.record(provider, "/w".into(), None))
        });
        assert_eq!(two.len(), 2);
    }

    #[test]
    fn a_conversation_is_read_again_only_when_it_changed() {
        let mut f = Fixture::new();
        let one = [user("/w/app", "one")];
        let path = f.write(".claude/projects/-w-app/s.jsonl", &one);
        assert_eq!(f.scan("/w/app"), [entry("s", "one", false)]);
        // Same size and time: taken as unchanged.
        let time = fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("time");
        f.write(".claude/projects/-w-app/s.jsonl", &[user("/w/app", "two")]);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(time))
            .expect("set time");
        assert_eq!(f.scan("/w/app"), [entry("s", "one", false)]);
        f.write(
            ".claude/projects/-w-app/s.jsonl",
            &[user("/w/app", "three")],
        );
        assert_eq!(f.scan("/w/app"), [entry("s", "three", false)]);
        fs::remove_file(&path).expect("delete");
        assert!(f.scan("/w/app").is_empty());
        assert!(f.cache.read.is_empty(), "forgotten with its file");
    }
}
