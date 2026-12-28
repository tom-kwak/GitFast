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
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:".contains(c);
        if !text.is_empty() && text.chars().all(plain) {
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
