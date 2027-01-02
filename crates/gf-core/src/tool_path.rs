//! Where gf looks for `git` and the tools git runs (git-lfs, credential
//! helpers, editors).
//!
//! An app opened from Finder or the Dock gets the bare system `PATH`
//! (`/usr/bin:/bin:/usr/sbin:/sbin`), not the shell's, so Homebrew's git,
//! git-lfs or `gh` would not be found. On Windows, Git for Windows may be
//! installed without being added to `PATH`. gf runs git with its own `PATH`
//! plus the folders the user's login shell adds (nvm, `~/.local/bin`, asdf:
//! where agent CLIs such as `claude` or `codex` live) and the usual install
//! folders it lacks. Computed once; the first call may run the login shell,
//! so gf warms it on a background thread at startup ([`warm`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
#[cfg(not(windows))]
use std::time::Duration;

/// `CREATE_NO_WINDOW`: a console child of a GUI app opens no console window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Folders added after the inherited `PATH` when missing from it.
#[cfg(not(windows))]
fn extra_dirs() -> Vec<PathBuf> {
    ["/opt/homebrew/bin", "/usr/local/bin"]
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

/// Folders added after the inherited `PATH` when missing from it: where
/// the Git for Windows installer puts `git.exe` (machine-wide or per user).
#[cfg(windows)]
fn extra_dirs() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut dirs = Vec::new();
    for base in [var("ProgramFiles"), var("ProgramW6432")]
        .into_iter()
        .flatten()
    {
        dirs.push(base.join("Git").join("cmd"));
    }
    if let Some(local) = var("LOCALAPPDATA") {
        dirs.push(local.join("Programs").join("Git").join("cmd"));
    }
    dirs
}

/// The `PATH` to run git with: the inherited one, then the folders only
/// the login shell has, then [`extra_dirs`].
pub fn tool_path() -> &'static OsStr {
    static PATH: OnceLock<OsString> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell: Vec<PathBuf> = login()
            .and_then(|out| parse_marked(out, "PATH"))
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        let extra: Vec<PathBuf> = shell.into_iter().chain(extra_dirs()).collect();
        with_extra(std::env::var_os("PATH"), &extra)
    })
}

/// Computes [`tool_path`] on a background thread, so that the login shell
/// it may run does not hold up the first caller (the UI thread).
pub fn warm() {
    std::thread::spawn(|| {
        tool_path();
    });
}

/// How long the login shell may take to print its `PATH`: a slow rc file
/// must not keep git from starting.
#[cfg(not(windows))]
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// Set, gf does not ask the login shell. `.cargo/config.toml` sets it for
/// whatever cargo runs: that has a terminal's `PATH` already, and each test
/// is a process of its own under nextest, which would run the shell (a second
/// or more, with the developer's rc files) again for every test.
#[cfg(not(windows))]
const NO_LOGIN_SHELL_ENV: &str = "GF_NO_LOGIN_SHELL";

/// The variables that move an agent's settings: one set only in the shell's
/// rc files has to reach gf too.
pub const AGENT_VARS: [&str; 3] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME"];

/// `name` (one of [`AGENT_VARS`]) as an agent in a terminal sees it: gf's
/// own, else the login shell's. Blocking on first use, like [`tool_path`].
pub fn agent_var(name: &str) -> Option<OsString> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .or_else(|| login().and_then(|out| parse_marked(out, name)))
}

/// Gives `cmd`, an agent's program, [`AGENT_VARS`] as its terminal would, so
/// that it looks in the folders gf does.
pub fn set_agent_vars(cmd: &mut std::process::Command) {
    for name in AGENT_VARS {
        if let Some(value) = agent_var(name) {
            cmd.env(name, value);
        }
    }
}

/// What the login shell printed, asked once.
fn login() -> Option<&'static str> {
    static LOGIN: OnceLock<Option<String>> = OnceLock::new();
    LOGIN.get_or_init(login_shell_output).as_deref()
}

/// What the user's login shell (`$SHELL`) says its `PATH` and
/// [`AGENT_VARS`] are, or `None` when it has none, fails or is too slow.
/// Windows apps inherit the user's variables.
#[cfg(not(windows))]
fn login_shell_output() -> Option<String> {
    if std::env::var_os(NO_LOGIN_SHELL_ENV).is_some() {
        return None;
    }
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty())?;
    shell_output(Path::new(&shell), LOGIN_SHELL_TIMEOUT)
}

#[cfg(windows)]
fn login_shell_output() -> Option<String> {
    None
}

fn markers(name: &str) -> (String, String) {
    (format!("__gf_{name}_start__"), format!("__gf_{name}_end__"))
}

/// Runs `shell` as an interactive login shell (`-ilc`, as a terminal does:
/// nvm sets `PATH` in `.zshrc`) and reads what it prints between markers,
/// past whatever its rc files print. Killed after `timeout`.
#[cfg(not(windows))]
fn shell_output(shell: &Path, timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    // fish joins a quoted path variable with `:` too.
    let script = std::iter::once("PATH")
        .chain(AGENT_VARS)
        .map(|name| {
            let (start, end) = markers(name);
            format!("printf '{start}%s{end}' \"${name}\"")
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut child = Command::new(shell)
        .args(["-i", "-l", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    // A process the rc files leave behind may hold stdout open: read on a
    // thread of its own and stop waiting at the deadline.
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = send.send(out);
    });
    let out = receive.recv_timeout(timeout).ok();
    let _ = child.kill();
    let _ = child.wait();
    Some(String::from_utf8_lossy(&out?).into_owned())
}

/// The value of `name` between the last pair of its markers, if not empty.
fn parse_marked(out: &str, name: &str) -> Option<OsString> {
    let (start, end) = markers(name);
    let from = out.rfind(&start)? + start.len();
    let len = out[from..].find(&end)?;
    let value = out[from..from + len].trim();
    (!value.is_empty()).then(|| value.into())
}

static GIT: OnceLock<PathBuf> = OnceLock::new();

/// Sets the git executable every git process uses (the `git.executable`
/// setting). Only the first call counts; call it before starting git.
pub fn set_git_program(git: impl Into<PathBuf>) {
    let _ = GIT.set(git.into());
}

/// The git executable to start: the configured one, else `git` from
/// [`tool_path`].
pub fn git_program() -> &'static Path {
    GIT.get().map_or(Path::new("git"), PathBuf::as_path)
}

/// `path` as git writes it: without the verbatim prefix `canonicalize`
/// adds on Windows, which git does not understand (`\\?\C:\x` → `C:\x`,
/// `\\?\UNC\server\share` → `\\server\share`). Unchanged elsewhere.
pub fn without_verbatim(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    match strip_verbatim(&path.to_string_lossy()) {
        Some(plain) => PathBuf::from(plain),
        None => path,
    }
}

/// `None`: no verbatim prefix.
fn strip_verbatim(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    Some(match rest.strip_prefix(r"UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => rest.to_owned(),
    })
}

/// Keeps a console program started by gf (git, mostly) from opening a
/// console window on Windows. Does nothing elsewhere.
pub fn hide_console(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// A blocking `git` command: [`git_program`] with gf's `PATH`, no console
/// window. For quick questions outside the runner (which is async).
pub fn git_command() -> std::process::Command {
    let mut cmd = std::process::Command::new(git_program());
    cmd.env("PATH", tool_path());
    hide_console(&mut cmd);
    cmd
}

/// Whether the git executable starts at all (`git --version`). Blocking.
pub fn git_available() -> bool {
    git_command()
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success())
}

/// What `program --version` prints (`git version 2.47.0`), or `None` when
/// it does not start or fails: checks a git executable before gf is told
/// to use it. Blocking.
pub fn git_version_of(program: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.env("PATH", tool_path());
    hide_console(&mut cmd);
    let out = cmd
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!version.is_empty()).then_some(version)
}

fn with_extra(path: Option<OsString>, extra: &[PathBuf]) -> OsString {
    let mut dirs: Vec<PathBuf> = path
        .as_deref()
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    for extra in extra {
        if !dirs.iter().any(|d| same_dir(d, extra)) {
            dirs.push(extra.clone());
        }
    }
    // Only separators inside a folder name fail here; keep what was inherited.
    std::env::join_paths(&dirs).unwrap_or_else(|_| path.unwrap_or_default())
}

#[cfg(not(windows))]
fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
}

/// Windows paths ignore case and a trailing separator.
#[cfg(windows)]
fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefixes_are_dropped_for_drives_and_shares() {
        let strip = |p| strip_verbatim(p);
        assert_eq!(strip(r"\\?\C:\w\gf").as_deref(), Some(r"C:\w\gf"));
        assert_eq!(
            strip(r"\\?\UNC\server\share\gf").as_deref(),
            Some(r"\\server\share\gf")
        );
        assert_eq!(strip(r"C:\w\gf"), None);
        assert_eq!(strip(r"\\server\share"), None);
    }

    #[test]
    fn git_version_names_a_working_git_only() {
        let version = git_version_of(Path::new("git")).expect("tests need git");
        assert!(version.starts_with("git version"), "{version}");
        assert_eq!(git_version_of(Path::new("/no/such/git")), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn missing_folders_are_added_after_the_inherited_ones() {
        let extra = extra_dirs();
        let p = with_extra(Some("/usr/bin:/bin".into()), &extra);
        assert_eq!(p, "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin");
        let p = with_extra(
            Some("/usr/local/bin:/opt/homebrew/bin:/usr/bin".into()),
            &extra,
        );
        assert_eq!(p, "/usr/local/bin:/opt/homebrew/bin:/usr/bin");
        assert_eq!(with_extra(None, &extra), "/opt/homebrew/bin:/usr/local/bin");
    }

    #[cfg(windows)]
    #[test]
    fn missing_folders_are_added_after_the_inherited_ones() {
        let extra = [PathBuf::from(r"C:\Program Files\Git\cmd")];
        let p = with_extra(Some(r"C:\Windows;C:\bin".into()), &extra);
        assert_eq!(p, r"C:\Windows;C:\bin;C:\Program Files\Git\cmd");
        // Already there, in another case and with a trailing separator.
        let p = with_extra(Some(r"c:\program files\git\cmd\;C:\bin".into()), &extra);
        assert_eq!(p, r"c:\program files\git\cmd\;C:\bin");
        assert_eq!(with_extra(None, &extra), r"C:\Program Files\Git\cmd");
    }

    #[cfg(not(windows))]
    #[test]
    fn the_path_is_read_between_the_markers() {
        let (start, end) = markers("PATH");
        let out = format!("motd\n{start}/a:/b{end}\nbye");
        assert_eq!(parse_marked(&out, "PATH"), Some("/a:/b".into()));
        assert_eq!(parse_marked(&format!("{start}{end}"), "PATH"), None);
        assert_eq!(parse_marked(&format!("{start}/a"), "PATH"), None);
        assert_eq!(parse_marked("no markers", "PATH"), None);
    }

    #[cfg(not(windows))] // Windows never asks a shell.
    #[test]
    fn tests_do_not_run_the_developers_login_shell() {
        assert!(
            std::env::var_os(NO_LOGIN_SHELL_ENV).is_some(),
            ".cargo/config.toml sets it"
        );
        assert_eq!(login_shell_output(), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_agents_variables_are_read_from_the_shells_output() {
        let (start, end) = markers("CODEX_HOME");
        let out = format!("motd\n{start}/x/codex{end}");
        assert_eq!(parse_marked(&out, "CODEX_HOME"), Some("/x/codex".into()));
        assert_eq!(parse_marked(&out, "COPILOT_HOME"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_login_shell_prints_its_path() {
        let out = shell_output(Path::new("/bin/sh"), LOGIN_SHELL_TIMEOUT).expect("sh");
        let path = parse_marked(&out, "PATH").expect("a PATH");
        assert!(
            std::env::split_paths(&path).any(|d| d.join("sh").is_file()),
            "{path:?}"
        );
        assert_eq!(
            shell_output(Path::new("/no/such/shell"), LOGIN_SHELL_TIMEOUT),
            None
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_shell_that_hangs_is_given_up() {
        let dir = std::env::temp_dir().join(format!("gf-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let shell = dir.join("slow-shell");
        std::fs::write(&shell, "#!/bin/sh\nsleep 30\n").expect("write");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let started = std::time::Instant::now();
        assert_eq!(shell_output(&shell, Duration::from_millis(200)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_program_defaults_to_git() {
        // Tests never call set_git_program.
        assert_eq!(git_program(), Path::new("git"));
    }
}
