//! The agents gf knows. Their hooks share one shape (`session_id`, `cwd`,
//! `hook_event_name`, `tool_name`, `tool_input` …), so a provider is a
//! table of names rather than code: which event is which, and which tools
//! write files or start a subagent.

use crate::role::TakenBy;

/// One agent CLI.
#[derive(Debug, PartialEq, Eq)]
pub struct Provider {
    /// Its key in hook commands and settings (`gf-agent-hook claude`).
    pub key: &'static str,
    /// Its name on screen.
    pub name: &'static str,
    /// Its short name beside its mark, where room is scarce: worktree
    /// cards, the list of shells, the status line.
    pub badge: &'static str,
    /// The program names a shell shows while it runs.
    pub programs: &'static [&'static str],
    pub events: Events,
    pub tools: Tools,
    /// What continues a session, before its id: `claude --resume `.
    pub resume: &'static str,
    /// How it takes a role it is started with.
    pub role: TakenBy,
    /// The option that names its model; `None`: gf cannot choose one.
    pub model: Option<&'static str>,
    /// How hard it thinks; `None`: gf cannot choose that.
    pub effort: Option<Effort>,
    /// Its terminal titles end in the project's name (`task | gf`).
    pub project_in_title: bool,
    /// Terminal titles that name no task.
    pub idle_titles: &'static [&'static str],
    /// Its sessions may run in one background server shared by every
    /// terminal, which also runs the hooks: they carry the environment of
    /// the shell that happened to start the server, so neither the socket
    /// nor the shell they name can be trusted.
    pub shared_server: bool,
    /// The variable it sets for a session it runs in the background, away
    /// from any terminal, whose hooks also carry the environment of some
    /// other shell: nothing of it belongs on a shell of gf's.
    pub background_env: Option<&'static str>,
    /// Its hooks run in the terminal it was started in, so one without a
    /// terminal is of a session elsewhere (a background server), which
    /// carries the environment of some other shell.
    pub needs_terminal: bool,
    /// It says what it does to its terminal (OSC 7501) as well: its prompts
    /// for the user, interrupts and the task's name, which its hooks do not
    /// tell. What it writes in the terminal's title is then no task.
    pub reports_status: bool,
    /// It reports so as well (without [`Self::reports_status`]), which gf
    /// reads only until its hooks tell: for an agent that is not connected,
    /// or before its first hook.
    pub reports_without_hooks: bool,
    /// The first and last of the marks that turn in its terminal title
    /// while it works.
    pub busy_marks: Option<(char, char)>,
    /// Events that older versions do not know, and the version seen to
    /// know them: one that does not may complain about its settings at
    /// every start.
    pub newer_events: &'static [(&'static str, Version)],
}

/// The efforts a CLI can be started with.
#[derive(Debug, PartialEq, Eq)]
pub struct Effort {
    pub by: EffortBy,
    /// The levels it documents. gf refuses others itself: Claude Code
    /// ignores one it does not know, and Codex fails only in its first turn.
    /// Which of them a model has is still the CLI's to say.
    pub levels: &'static [&'static str],
}

/// How a CLI is told its effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortBy {
    /// This option.
    Option(&'static str),
    /// `model_reasoning_effort` in a profile, `-p` (Codex has no option).
    Profile,
}

/// An agent's version (`2.1.337`).
pub type Version = (u32, u32, u32);

/// The version in what `<agent> --version` prints: `2.1.356 (Claude Code)`.
pub fn version_in(text: &str) -> Option<Version> {
    text.split_whitespace().find_map(|word| {
        let mut parts = word.trim_start_matches('v').splitn(3, '.');
        let mut next = || {
            let part = parts.next()?;
            let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            part[..digits].parse().ok()
        };
        Some((next()?, next()?, next()?))
    })
}

/// Hook event names, per meaning. An event may have several names.
#[derive(Debug, PartialEq, Eq)]
pub struct Events {
    pub session_start: &'static [&'static str],
    pub prompt: &'static [&'static str],
    pub tool_start: &'static [&'static str],
    pub tool_end: &'static [&'static str],
    pub tool_failure: &'static [&'static str],
    /// Asks the user to allow a tool.
    pub permission: &'static [&'static str],
    /// A notice that may say it waits for the user (`notification_type`).
    pub notification: &'static [&'static str],
    pub subagent_start: &'static [&'static str],
    pub subagent_stop: &'static [&'static str],
    pub turn_end: &'static [&'static str],
    /// The turn was cut short (an interrupt, an API failure): the agent
    /// aborted what it ran, subagents included, without stopping them.
    pub turn_abort: &'static [&'static str],
    pub session_end: &'static [&'static str],
}

/// Tool names, per meaning.
#[derive(Debug, PartialEq, Eq)]
pub struct Tools {
    /// Tools whose input names the file they write.
    pub writes: &'static [&'static str],
    /// Tools whose input is a patch naming the files it touches
    /// (`*** Update File: x`).
    pub patches: &'static [&'static str],
    /// Tools that start a subagent.
    pub spawns: &'static [&'static str],
    /// Tools that put a question to the user (`questions[].question`).
    pub questions: &'static [&'static str],
}

pub const CLAUDE: Provider = Provider {
    key: "claude",
    name: "Claude Code",
    badge: "Claude",
    programs: &["claude"],
    resume: "claude --resume ",
    role: TakenBy::SystemPromptFile,
    model: Some("--model"),
    effort: Some(Effort {
        by: EffortBy::Option("--effort"),
        levels: &["low", "medium", "high", "xhigh", "max"],
    }),
    project_in_title: false,
    idle_titles: &["Claude Code"],
    shared_server: false,
    // `claude --bg`, `/bg`: run by a supervisor (seen in 2.1.356).
    background_env: Some("CLAUDE_JOB_DIR"),
    needs_terminal: false,
    reports_status: false,
    reports_without_hooks: false,
    busy_marks: Some(('◐', '◑')),
    // 2.1.300 to 2.1.330 warn about `Interrupt` before each session.
    newer_events: &[
        ("Interrupt", (2, 1, 337)),
        ("PermissionDenied", (2, 1, 300)),
    ],
    events: Events {
        session_start: &["SessionStart"],
        prompt: &["UserPromptSubmit"],
        tool_start: &["PreToolUse"],
        tool_end: &["PostToolUse"],
        // `PermissionDenied`: auto mode turned the tool down.
        tool_failure: &["PostToolUseFailure", "PermissionDenied"],
        permission: &["PermissionRequest"],
        notification: &["Notification"],
        subagent_start: &["SubagentStart"],
        subagent_stop: &["SubagentStop"],
        turn_end: &["Stop"],
        // `Interrupt`: Esc, also on a permission prompt, or No there.
        turn_abort: &["StopFailure", "Interrupt"],
        session_end: &["SessionEnd"],
    },
    tools: Tools {
        writes: &["Write", "Edit", "MultiEdit", "NotebookEdit"],
        patches: &[],
        spawns: &["Agent", "Task"],
        questions: &["AskUserQuestion"],
    },
};

pub const CODEX: Provider = Provider {
    key: "codex",
    name: "Codex",
    badge: "Codex",
    programs: &["codex"],
    resume: "codex resume ",
    role: TakenBy::Profile,
    model: Some("-m"),
    // The levels of its configuration (0.180.0).
    effort: Some(Effort {
        by: EffortBy::Profile,
        levels: &[
            "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
        ],
    }),
    project_in_title: true,
    idle_titles: &[],
    // `daemon_auto_start`, on by default (seen in 0.179.0).
    shared_server: true,
    background_env: None,
    needs_terminal: false,
    reports_status: false,
    reports_without_hooks: true,
    busy_marks: Some(('\u{2800}', '\u{28ff}')),
    newer_events: &[],
    events: Events {
        session_start: &["SessionStart"],
        prompt: &["UserPromptSubmit"],
        tool_start: &["PreToolUse"],
        tool_end: &["PostToolUse"],
        tool_failure: &[],
        permission: &["PermissionRequest"],
        notification: &[],
        subagent_start: &["SubagentStart"],
        subagent_stop: &["SubagentStop"],
        turn_end: &["Stop"],
        turn_abort: &["Interrupt"],
        session_end: &["SessionEnd"],
    },
    tools: Tools {
        writes: &[],
        // Codex often writes with a shell command instead; the repository
        // watcher sees those.
        patches: &["apply_patch"],
        spawns: &["collaborationspawn_agent", "spawn_agent"],
        questions: &[],
    },
};

/// GitHub Copilot CLI. It runs hooks under Claude Code's event names with
/// Claude Code's fields, except for a few events (`PermissionRequest`,
/// `SubagentStart`) that keep its own camelCase fields and carry no event
/// name: gf leaves those out and reads permission prompts from
/// `Notification`, which Copilot sends only when it asks (its
/// `PermissionRequest` also fires for tools that are allowed anyway).
pub const COPILOT: Provider = Provider {
    key: "copilot",
    name: "GitHub Copilot CLI",
    badge: "Copilot",
    programs: &["copilot"],
    resume: "copilot --resume=",
    role: TakenBy::InstructionsDir,
    model: Some("--model"),
    effort: Some(Effort {
        by: EffortBy::Option("--reasoning-effort"),
        levels: &["none", "minimal", "low", "medium", "high", "xhigh", "max"],
    }),
    project_in_title: false,
    idle_titles: &["GitHub Copilot"],
    shared_server: false,
    background_env: None,
    needs_terminal: false,
    reports_status: false,
    reports_without_hooks: true,
    busy_marks: None,
    newer_events: &[],
    events: Events {
        session_start: &["SessionStart"],
        prompt: &["UserPromptSubmit"],
        tool_start: &["PreToolUse"],
        tool_end: &["PostToolUse"],
        tool_failure: &["PostToolUseFailure"],
        permission: &[],
        notification: &["Notification"],
        // A subagent's prompt (`UserPromptSubmit` with `agent_id`) starts it.
        subagent_start: &[],
        subagent_stop: &["SubagentStop"],
        turn_end: &["Stop"],
        turn_abort: &[],
        session_end: &["SessionEnd"],
    },
    tools: Tools {
        writes: &["Write", "Edit"],
        // Its `Edit` may carry an `apply_patch` patch instead of a path.
        patches: &["Edit"],
        spawns: &["Agent"],
        questions: &[],
    },
};

/// Antigravity CLI (`agy`). Its hooks have a shape of their own, which
/// [`event::parse`] turns into the common one, and no event for permission
/// prompts, interrupts or answers: it reports those to the terminal
/// (docs/AI_INTEGRATION.md §3.6).
///
/// [`event::parse`]: crate::event::parse
pub const ANTIGRAVITY: Provider = Provider {
    key: "antigravity",
    name: "Antigravity CLI",
    badge: "Agy",
    programs: &["agy"],
    resume: "agy --conversation ",
    role: TakenBy::Message,
    model: Some("--model"),
    effort: Some(Effort {
        by: EffortBy::Option("--effort"),
        levels: &["none", "low", "medium", "high", "xhigh", "max"],
    }),
    project_in_title: false,
    idle_titles: &[],
    shared_server: false,
    background_env: None,
    // `agy --server` runs the hooks in a background server (1.6.4).
    needs_terminal: true,
    reports_status: true,
    reports_without_hooks: false,
    busy_marks: None,
    // Before 1.5.30 a hook that says nothing of a decision could deny the
    // tool: the bridge never says anything.
    newer_events: &[("PreToolUse", (1, 5, 30))],
    events: Events {
        // With the first prompt, not when the agent starts.
        session_start: &["SessionStart"],
        // Before each call of the model: the first of a turn is its prompt.
        prompt: &["PreInvocation"],
        tool_start: &["PreToolUse"],
        tool_end: &["PostToolUse"],
        tool_failure: &[],
        permission: &[],
        notification: &[],
        // A subagent is a conversation of its own that names its root.
        subagent_start: &[],
        subagent_stop: &[],
        turn_end: &["Stop"],
        turn_abort: &[],
        session_end: &[],
    },
    tools: Tools {
        writes: &["write_file", "edit_file"],
        patches: &[],
        spawns: &["invoke_subagent"],
        questions: &["ask_question"],
    },
};

pub const ALL: [&Provider; 4] = [&CLAUDE, &CODEX, &COPILOT, &ANTIGRAVITY];

/// Gemini CLI, which gf no longer follows (see docs/AI_INTEGRATION.md): kept
/// only so a hook that gf 0.3.x put into `~/.gemini/settings.json` can still
/// be taken out. Not in [`ALL`], and [`find`] does not know it.
pub const LEGACY_GEMINI: Provider = Provider {
    key: "gemini",
    name: "Gemini CLI (no longer supported)",
    badge: "Gemini",
    programs: &["gemini"],
    resume: "",
    role: TakenBy::Message,
    model: None,
    effort: None,
    project_in_title: false,
    idle_titles: &[],
    shared_server: false,
    background_env: None,
    needs_terminal: false,
    reports_status: false,
    reports_without_hooks: false,
    busy_marks: None,
    newer_events: &[],
    events: Events {
        session_start: &[],
        prompt: &[],
        tool_start: &[],
        tool_end: &[],
        tool_failure: &[],
        permission: &[],
        notification: &[],
        subagent_start: &[],
        subagent_stop: &[],
        turn_end: &[],
        turn_abort: &[],
        session_end: &[],
    },
    tools: Tools {
        writes: &[],
        patches: &[],
        spawns: &[],
        questions: &[],
    },
};

/// Providers that are no longer supported but may still have gf's hook.
pub const LEGACY: [&Provider; 1] = [&LEGACY_GEMINI];

/// Whether an agent's session id can be put into a command line as it is.
pub fn valid_session(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Provider {
    /// Whether `program`, as a shell names what it runs, is this agent.
    /// Claude Code's npm package runs as `claude.exe` on macOS too.
    pub fn runs_as(&self, program: &str) -> bool {
        self.programs
            .contains(&program.strip_suffix(".exe").unwrap_or(program))
    }

    /// The command line that continues `session`; `None` for an id that is
    /// not safe to type into a shell.
    pub fn resume_line(&self, session: &str) -> Option<String> {
        (!self.resume.is_empty() && valid_session(session))
            .then(|| format!("{}{session}", self.resume))
    }

    /// How much gf gets of what it says at the end of a turn, in bytes, when
    /// that is less than all: its status report has no more (OSC 7501).
    pub fn answer_limit(&self) -> Option<usize> {
        self.reports_status.then_some(2 << 10)
    }

    /// The key that stops the turn it is on. Not to be sent twice at once:
    /// that ends Claude Code and Copilot, and opens the list of earlier
    /// prompts in Codex.
    pub fn stop_key(&self) -> &'static [u8] {
        match self.key {
            // In Claude Code's vim mode (2.1.358) the first Esc only leaves
            // INSERT; in Copilot (1.0.129) Esc does nothing.
            "claude" | "copilot" => b"\x03",
            // Ctrl+C ends an idle Codex (0.180.0). In its vim mode, too, the
            // first Esc only leaves INSERT.
            _ => b"\x1b",
        }
    }

    /// The key that stops the turn it is on when its shell is closed next: it
    /// may end it too.
    pub fn end_key(&self) -> &'static [u8] {
        match self.key {
            "codex" => b"\x03",
            _ => self.stop_key(),
        }
    }

    /// Whether it tells gf that the user stopped its turn. Of one that does
    /// not, only its silence tells.
    pub fn tells_of_stop(&self) -> bool {
        self.reports_status || !self.events.turn_abort.is_empty()
    }

    /// Whether a turn can stop without the hook that tells of it, and a
    /// second key then does nothing but show that: at work it brings the
    /// hook. Claude Code's (2.1.358) does not come while the hooks of the
    /// prompt still run, nor at all before 2.1.337. Codex tells in time, and
    /// a second key opens a list at its prompt.
    pub fn may_stop_untold(&self) -> bool {
        self.key == "claude"
    }
}

/// The provider with this key.
pub fn find(key: &str) -> Option<&'static Provider> {
    ALL.into_iter().find(|p| p.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_stopped_by_a_key_that_works_in_vim_mode_and_ends_nobody() {
        let keys = ALL.map(|p| (p.key, p.stop_key(), p.end_key(), p.tells_of_stop()));
        let (esc, ctrl_c) = (&b"\x1b"[..], &b"\x03"[..]);
        assert_eq!(
            keys,
            [
                ("claude", ctrl_c, ctrl_c, true),
                // Ctrl+C ends one whose turn is just over.
                ("codex", esc, ctrl_c, true),
                ("copilot", ctrl_c, ctrl_c, false),
                ("antigravity", esc, esc, true),
            ]
        );
        let untold = ALL.into_iter().filter(|p| p.may_stop_untold());
        assert_eq!(untold.map(|p| p.key).collect::<Vec<_>>(), ["claude"]);
    }
    use crate::transport::Envelope;

    #[test]
    fn every_key_can_travel_to_gf() {
        for p in ALL {
            assert!(Envelope::valid_name(p.key), "{}", p.key);
            assert_eq!(find(p.key), Some(p));
        }
        assert_eq!(find("nope"), None);
    }

    #[test]
    fn an_agent_is_known_by_its_program() {
        assert!(CLAUDE.runs_as("claude"));
        assert!(CLAUDE.runs_as("claude.exe"));
        assert!(!CLAUDE.runs_as("codex"));
        assert!(!CLAUDE.runs_as("claude-desktop"));
    }

    #[test]
    fn a_version_is_read_from_what_the_agent_prints() {
        assert_eq!(version_in("2.1.356 (Claude Code)\n"), Some((2, 1, 356)));
        assert_eq!(version_in("codex-cli 0.179.0-beta.1"), Some((0, 179, 0)));
        assert_eq!(version_in("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(version_in("claude 2"), None);
        assert_eq!(version_in(""), None);
        // Newer by number, not by letters.
        assert!((2, 1, 1000) > (2, 1, 337));
    }

    #[test]
    fn a_session_is_continued_by_its_id_only() {
        let id = "22fefaa4-7f03-41ac-9cfe-44b7979b7178";
        let lines = ALL.map(|p| p.resume_line(id).expect("a line"));
        assert_eq!(
            lines,
            [
                format!("claude --resume {id}"),
                format!("codex resume {id}"),
                format!("copilot --resume={id}"),
                format!("agy --conversation {id}"),
            ]
        );
        for bad in ["", "a b", "a;b", "$(x)", "-r", "a\rb", "../a"] {
            assert_eq!(CLAUDE.resume_line(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_legacy_provider_is_not_followed() {
        for p in LEGACY {
            assert_eq!(find(p.key), None, "{}", p.key);
            assert!(crate::install::events(p, None).is_empty(), "{}", p.key);
        }
    }
}
