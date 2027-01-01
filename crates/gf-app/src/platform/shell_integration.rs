//! What makes a shell tell gf when a command ends and how (OSC 133,
//! docs/FEATURES.md, the terminal). The user's own startup files are neither
//! changed nor skipped.
//!
//! fish 4 does so by itself. PowerShell is left out: whether ConPTY passes
//! the marks on is not verified.

use std::path::Path;

const ZSHENV: &str = include_str!("shell_integration.zsh");

/// bash runs it before each prompt, and keeps the status it found. The one
/// place for it without replacing startup files: bash 3.2 has no `$PS0`, so
/// there only ends are told. Startup files may put commands of their own in
/// front, which change `$?`: the first prompt, whose status is of no command,
/// then puts a part before those that keeps it.
const PROMPT_COMMAND: &str = concat!(
    r#"__gf_exit=${__gf_first-$?}; printf '\033]133;D;%s;aid=%s\007' "$__gf_exit" "$$"; "#,
    r#"case $PROMPT_COMMAND in __gf_*) ;; *) "#,
    r#"PROMPT_COMMAND='__gf_first=$?; (exit $__gf_first); '$PROMPT_COMMAND;; esac; "#,
    r#"(exit "$__gf_exit")"#
);
const PS0: &str = r"\e]133;C;aid=$$\a";

/// The variables to start `shell` with. `files`: the folder for what gf
/// places for its shells.
pub fn env(shell: &str, files: &Path) -> Vec<(String, String)> {
    let var = |name: &str| std::env::var(name).ok();
    let name = Path::new(shell).file_name().and_then(|n| n.to_str());
    match name {
        Some("zsh") => {
            // The shell starts in another folder than gf (`GF_HOME=tmp`).
            let Ok(dir) = std::path::absolute(files.join("zsh")) else {
                return Vec::new();
            };
            // Without the file zsh would read none of the user's either.
            if let Err(error) = place(&dir) {
                tracing::warn!(%error, "no shell integration");
                return Vec::new();
            }
            let Some(dir) = dir.to_str() else {
                return Vec::new();
            };
            let own = var("ZDOTDIR").map(|own| ("GF_ZDOTDIR".to_owned(), own));
            let ours = ("ZDOTDIR".to_owned(), dir.to_owned());
            own.into_iter().chain([ours]).collect()
        }
        Some("bash") => [("PROMPT_COMMAND", PROMPT_COMMAND), ("PS0", PS0)]
            .into_iter()
            .filter(|(name, _)| var(name).is_none())
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Writes the file zsh reads first, unless it is there.
fn place(dir: &Path) -> std::io::Result<()> {
    let file = dir.join(".zshenv");
    if std::fs::read(&file).is_ok_and(|there| there == ZSHENV.as_bytes()) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    // Whole at once: another gf may be starting a shell.
    let new = dir.join(format!(".zshenv.{}", std::process::id()));
    std::fs::write(&new, ZSHENV)?;
    std::fs::rename(&new, &file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    /// What `shell`, interactive, writes for these lines, with a home of
    /// its own holding `rc`.
    fn run(shell: &str, rc: (&str, &str), lines: &str) -> Option<String> {
        use std::io::Write;
        Path::new(shell).exists().then_some(())?;
        let home = tempfile::tempdir().expect("home");
        std::fs::write(home.path().join(rc.0), rc.1).expect("rc");
        let files = tempfile::tempdir().expect("files");
        let mut child = Command::new(shell)
            .arg("-i")
            .env("HOME", home.path())
            .env_remove("ZDOTDIR")
            .envs(env(shell, files.path()))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("shell");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(lines.as_bytes()).expect("lines");
        drop(stdin);
        let out = child.wait_with_output().expect("output").stdout;
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    #[test]
    fn zsh_tells_how_a_command_ends_and_reads_the_users_files() {
        let rc = (".zshrc", "mine=read\nprecmd_functions+=(true)\n");
        let lines = "(exit 7)\necho \"$mine ${ZDOTDIR-unset} $?\"\n";
        let Some(out) = run("/bin/zsh", rc, lines) else {
            return;
        };
        assert!(out.contains("\x1b]133;C;aid="), "{out:?}");
        assert!(out.contains("\x1b]133;D;7;aid="), "{out:?}");
        assert!(out.contains("read unset 7"), "{out:?}");
    }

    #[test]
    fn bash_tells_how_a_command_ends_and_reads_the_users_files() {
        let lines = "(exit 7)\necho \"$mine $?\"\n";
        let Some(out) = run("/bin/bash", (".bashrc", "mine=read\n"), lines) else {
            return;
        };
        assert!(out.contains("\x1b]133;D;7;aid="), "{out:?}");
        assert!(out.contains("read 7"), "{out:?}");
    }

    #[test]
    fn bash_tells_the_status_past_prompt_commands_of_the_users() {
        for own in [
            "PROMPT_COMMAND=\"true; $PROMPT_COMMAND\"\n",
            "PROMPT_COMMAND=\"$PROMPT_COMMAND; true\"\n",
            "PROMPT_COMMAND=\"seen=\\$?; $PROMPT_COMMAND\"\n",
        ] {
            let lines = "true\n(exit 7)\necho \"at ${seen-7} $?\"\n(exit 9)\n";
            let Some(out) = run("/bin/bash", (".bashrc", own), lines) else {
                return;
            };
            let told: Vec<_> = (out.split("\x1b]133;D;").skip(2))
                .filter_map(|rest| rest.split(';').next())
                .collect();
            assert_eq!(told, ["0", "7", "0", "9"], "{own}: {out:?}");
            assert!(out.contains("at 7 "), "{own}: {out:?}");
        }
    }

    #[test]
    fn zsh_is_given_a_folder_it_finds_from_anywhere() {
        let here = std::env::current_dir().expect("folder");
        let files = tempfile::tempdir_in(&here).expect("files");
        let relative = files.path().strip_prefix(&here).expect("inside");
        let env = env("/bin/zsh", relative);
        let (_, dir) = env.iter().find(|(n, _)| n == "ZDOTDIR").expect("set");
        assert!(Path::new(dir).is_absolute(), "{dir}");
    }

    #[test]
    fn other_shells_start_as_they_are() {
        let files = tempfile::tempdir().expect("files");
        for shell in ["/opt/homebrew/bin/fish", "/bin/sh", "powershell.exe"] {
            assert!(env(shell, files.path()).is_empty(), "{shell}");
        }
    }
}
