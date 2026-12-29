//! Antigravity CLI's hook input (`conversationId`, `toolCall.args.Path` …)
//! in the fields the other agents share, and what its few events mean.

use serde_json::{Value, json};

use super::{Abort, EventKind, Failure, text};

/// `raw` with the common names. `None` for the Antigravity app and IDE:
/// they run the same `hooks.json` and may have been started from a shell of
/// gf's, but are not in it.
pub(super) fn common(raw: &Value) -> Option<Value> {
    if text(raw, "transcriptPath").is_some_and(|path| {
        !path
            .split(['/', '\\'])
            .any(|folder| folder == "antigravity-cli")
    }) {
        return None;
    }
    let conversation = text(raw, "conversationId")?;
    let root = text(raw, "rootConversationId").unwrap_or(conversation);
    let mut out = json!({
        "hook_event_name": raw.get("hookEventName")?,
        "session_id": root,
        "cwd": raw.get("cwd"),
        "prompt": raw.get("lastUserInput"),
        "tool_input": {},
    });
    if root != conversation {
        out["agent_id"] = conversation.into();
    }
    for key in ["invocationNum", "terminationReason", "fullyIdle", "error"] {
        out[key] = raw.get(key).cloned().unwrap_or_default();
    }
    if let Some(call) = raw.get("toolCall") {
        out["tool_name"] = call.get("name").cloned().unwrap_or_default();
        let args = call.get("args").unwrap_or(&Value::Null);
        out["tool_input"] = input(args);
    }
    Some(out)
}

/// The arguments that say what a tool acts on.
fn input(args: &Value) -> Value {
    let mut out = json!({});
    for (theirs, common) in [
        ("Path", "path"),
        ("CommandLine", "command"),
        ("query", "query"),
        ("Uri", "url"),
        ("questions", "questions"),
        // Of a subagent, of an MCP tool, of the rest.
        ("Role", "description"),
        ("ToolName", "description"),
        ("toolSummary", "description"),
    ] {
        if let Some(value) = args.get(theirs)
            && out.get(common).is_none()
        {
            out[common] = value.clone();
        }
    }
    // The documented form starts several at once.
    if let Some(role) = args.pointer("/Subagents/0/Role") {
        out["description"] = role.clone();
    }
    out
}

/// What an event read as `kind` by its name means. `None`: nothing new.
pub(super) fn kind(kind: EventKind, raw: &Value, subagent: bool) -> Option<EventKind> {
    Some(match kind {
        EventKind::SessionStarted if subagent => EventKind::SubagentStarted,
        // The model is called again after each tool.
        EventKind::PromptSubmitted if raw["invocationNum"].as_u64() != Some(0) => return None,
        // Its question shows now, and has no other event.
        EventKind::ToolStarted(tool) if tool.question.is_some() => {
            EventKind::PermissionAsked(Some(tool))
        }
        EventKind::ToolFinished(tool) if text(raw, "error").is_some() => {
            EventKind::ToolFailed(tool)
        }
        EventKind::TurnEnded { message } if subagent => {
            // Its own subagents may still run.
            if paused(raw) {
                return None;
            }
            EventKind::SubagentStopped { message }
        }
        EventKind::TurnEnded { message } => match text(raw, "terminationReason") {
            Some("ERROR") => {
                EventKind::TurnAborted(Abort::Failed(Failure::new(None, text(raw, "error"))))
            }
            Some("USER_CANCELED") => EventKind::TurnAborted(Abort::ByUser),
            _ if paused(raw) => EventKind::TurnPaused,
            _ => EventKind::TurnEnded { message },
        },
        kind => kind,
    })
}

/// Whether it stopped only until its background work is done.
fn paused(raw: &Value) -> bool {
    raw["fullyIdle"].as_bool() == Some(false)
}
