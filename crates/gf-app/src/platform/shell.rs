//! How the terminal's shell takes an argument, and a variable for one
//! program, in a line gf types into it.

use super::terminal_shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// sh, bash, zsh and their like.
    Posix,
    Fish,
    /// PowerShell, Windows' own or `pwsh`.
    Pwsh,
}

/// The command `program` with `args` after it for `shell`. `None`: gf does
/// not know how to write one of them for it.
pub fn command(shell: Option<Shell>, program: &str, args: &[String]) -> Option<String> {
    match shell {
        Some(shell) => Some(shell.line(program, args, None)),
        // Plain words are the same in all of them.
        None => (args.iter().all(|arg| is_plain(arg)))
            .then(|| [&[program.to_owned()], args].concat().join(" ")),
    }
}

/// Whether every shell takes `text` as one word, as it is.
fn is_plain(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:".contains(c);
    !text.is_empty() && text.chars().all(plain)
}

impl Shell {
    /// The shell of gf's terminals; `None`: one gf does not know how to
    /// write for.
    pub fn of_terminal() -> Option<Self> {
        Self::of(&terminal_shell())
    }

    fn of(program: &str) -> Option<Self> {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let name = name.to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "sh" | "bash" | "zsh" | "dash" | "ksh" => Some(Self::Posix),
            "fish" => Some(Self::Fish),
            "powershell" | "pwsh" => Some(Self::Pwsh),
            _ => None,
        }
    }

    /// Whether [`Self::line`] can put a value before what a list variable
    /// holds already.
    pub fn sets_lists(self) -> bool {
        // fish has another syntax for it, which is not verified.
        self != Self::Fish
    }

    /// The command `program` with `args` after it. `env` is set for that
    /// program alone, in front of the comma separated list the variable has.
    pub fn line(self, program: &str, args: &[String], env: Option<(&str, &str)>) -> String {
        let mut line = program.to_owned();
        for arg in args {
            line.push(' ');
            line.push_str(&self.quote(arg));
        }
        let Some((name, value)) = env else {
            return line;
        };
        let value = self.quote(value);
        match self {
            Self::Posix => format!("{name}={value}\"${{{name}:+,${name}}}\" {line}"),
            Self::Fish => format!("{name}={value} {line}"),
            // It has no assignment for one command: put back afterwards.
            Self::Pwsh => format!(
                "$gfOld = $env:{name}; $env:{name} = (@({value}, $gfOld) | Where-Object {{ $_ }}) \
                 -join ','; try {{ {line} }} finally {{ $env:{name} = $gfOld }}"
            ),
        }
    }

    /// `text` as one word, as it is.
    fn quote(self, text: &str) -> String {
        if is_plain(text) {
            return text.to_owned();
        }
        match self {
            Self::Posix | Self::Fish => format!("'{}'", text.replace('\'', "'\\''")),
            // PowerShell takes typographic quotes for quotes too.
            Self::Pwsh => {
                let doubled = text.chars().fold(String::new(), |mut out, c| {
                    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                        out.push(c);
                    }
                    out.push(c);
                    out
                });
                format!("'{doubled}'")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_are_told_by_their_program() {
        assert_eq!(Shell::of("/bin/zsh"), Some(Shell::Posix));
        assert_eq!(Shell::of("/opt/homebrew/bin/fish"), Some(Shell::Fish));
        assert_eq!(Shell::of("powershell.exe"), Some(Shell::Pwsh));
        assert_eq!(Shell::of("/usr/local/bin/nu"), None);
    }

    #[test]
    fn arguments_are_quoted_only_where_they_must_be() {
        let args = ["-p".to_owned(), "gf-role-r1".to_owned()];
        assert_eq!(
            Shell::Posix.line("codex", &args, None),
            "codex -p gf-role-r1"
        );
        let path = ["--f".to_owned(), "/a b/it's $HOME.md".to_owned()];
        assert_eq!(
            Shell::Posix.line("claude", &path, None),
            r"claude --f '/a b/it'\''s $HOME.md'"
        );
        assert_eq!(
            Shell::Pwsh.line("claude", &path, None),
            "claude --f '/a b/it''s $HOME.md'"
        );
        let env = Some(("DIRS", r"C:\Users\A B\roles"));
        assert_eq!(
            Shell::Pwsh.line("copilot", &[], env),
            "$gfOld = $env:DIRS; $env:DIRS = (@('C:\\Users\\A B\\roles', $gfOld) | Where-Object \
             { $_ }) -join ','; try { copilot } finally { $env:DIRS = $gfOld }"
        );
    }

    #[test]
    fn a_model_is_one_word_in_every_shell() {
        let line = |shell, model: &str| {
            command(shell, "claude", &["--model".to_owned(), model.to_owned()])
        };
        for shell in [Shell::Posix, Shell::Fish, Shell::Pwsh] {
            assert_eq!(
                line(Some(shell), "opus[1m]").as_deref(),
                Some("claude --model 'opus[1m]'"),
                "{shell:?}"
            );
        }
        assert_eq!(line(None, "opus").as_deref(), Some("claude --model opus"));
        assert_eq!(line(None, "opus[1m]"), None);
        assert_eq!(command(None, "claude", &[]).as_deref(), Some("claude"));
    }

    /// What the line does, asked of the shell itself.
    #[cfg(unix)]
    #[test]
    fn a_posix_shell_reads_the_line_as_meant() {
        let value = "/a dir/it's \"here\" $x";
        let program = "sh -c 'printf \"%s|\" \"$DIRS\" \"$@\"' sh";
        let args = [value.to_owned()];
        let line = Shell::Posix.line(program, &args, Some(("DIRS", value)));
        let said = |before: Option<&str>| {
            let mut shell = std::process::Command::new("sh");
            shell.arg("-c").arg(&line).env_remove("DIRS");
            if let Some(before) = before {
                shell.env("DIRS", before);
            }
            String::from_utf8(shell.output().expect("sh").stdout).expect("text")
        };
        assert_eq!(said(None), format!("{value}|{value}|"));
        assert_eq!(said(Some("/mine")), format!("{value},/mine|{value}|"));
    }
}
