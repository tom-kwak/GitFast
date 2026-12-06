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
        turn_end: &["Stop", "StopFailure"],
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
        turn_end: &["Stop", "Interrupt"],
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

/// Event names from the Gemini CLI hook reference; only the session events
/// were seen live (P0).
pub const GEMINI: Provider = Provider {
    key: "gemini",
    name: "Gemini CLI",
    programs: &["gemini"],
    events: Events {
        session_start: &["SessionStart"],
        prompt: &["BeforeAgent"],
        tool_start: &["BeforeTool"],
        tool_end: &["AfterTool"],
        tool_failure: &[],
        permission: &[],
        notification: &["Notification"],
        subagent_start: &[],
        subagent_stop: &[],
        turn_end: &["AfterAgent"],
        session_end: &["SessionEnd"],
    },
    tools: Tools {
        writes: &["write_file", "replace"],
        patches: &[],
        spawns: &[],
    },
};

pub const ALL: [&Provider; 3] = [&CLAUDE, &CODEX, &GEMINI];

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
}
