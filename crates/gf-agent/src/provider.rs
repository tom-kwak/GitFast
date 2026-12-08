//! The agents gf knows. Their hooks share one shape (`session_id`, `cwd`,
//! `hook_event_name`, `tool_name`, `tool_input` …), so a provider is a
//! table of names rather than code: which event is which, and which tools
//! write files or start a subagent.

/// One agent CLI.
#[derive(Debug, PartialEq, Eq)]
pub struct Provider {
    /// Its key in hook commands and settings (`gf-agent-hook claude`).
    pub key: &'static str,
    /// Its name on screen.
    pub name: &'static str,
    /// The program names a shell shows while it runs.
    pub programs: &'static [&'static str],
    pub events: Events,
    pub tools: Tools,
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
    /// A notice that may be a permission prompt (`notification_type`).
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
}

pub const CLAUDE: Provider = Provider {
    key: "claude",
    name: "Claude Code",
    programs: &["claude"],
    events: Events {
        session_start: &["SessionStart"],
        prompt: &["UserPromptSubmit"],
        tool_start: &["PreToolUse"],
        tool_end: &["PostToolUse"],
        tool_failure: &["PostToolUseFailure"],
        permission: &["PermissionRequest"],
        notification: &["Notification"],
        subagent_start: &["SubagentStart"],
        subagent_stop: &["SubagentStop"],
        turn_end: &["Stop"],
        turn_abort: &["StopFailure"],
        session_end: &["SessionEnd"],
    },
    tools: Tools {
        writes: &["Write", "Edit", "MultiEdit", "NotebookEdit"],
        patches: &[],
        spawns: &["Agent", "Task"],
    },
};

pub const CODEX: Provider = Provider {
    key: "codex",
    name: "Codex",
    programs: &["codex"],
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
    programs: &["copilot"],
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
    },
};

pub const ALL: [&Provider; 3] = [&CLAUDE, &CODEX, &COPILOT];

/// Gemini CLI, which gf no longer follows (see docs/AI_INTEGRATION.md): kept
/// only so a hook that gf 0.3.x put into `~/.gemini/settings.json` can still
/// be taken out. Not in [`ALL`], and [`find`] does not know it.
pub const LEGACY_GEMINI: Provider = Provider {
    key: "gemini",
    name: "Gemini CLI (no longer supported)",
    programs: &["gemini"],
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
    },
};

/// Providers that are no longer supported but may still have gf's hook.
pub const LEGACY: [&Provider; 1] = [&LEGACY_GEMINI];

/// The provider with this key.
pub fn find(key: &str) -> Option<&'static Provider> {
    ALL.into_iter().find(|p| p.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn a_legacy_provider_is_not_followed() {
        for p in LEGACY {
            assert_eq!(find(p.key), None, "{}", p.key);
            assert!(crate::install::events(p).is_empty(), "{}", p.key);
        }
    }
}
