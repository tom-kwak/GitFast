//! A hook's JSON, read into what gf shows: [`AgentEvent`].
//!
//! Reading is lenient: unknown events give `None`, missing fields are left
//! out, and nothing here fails on an agent version that adds fields.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::provider::Provider;

mod antigravity;

/// Longest tool summary, in characters.
const SUMMARY_CHARS: usize = 80;
/// Longest message kept from an agent, in characters.
const MESSAGE_CHARS: usize = 600;

/// One thing an agent did, from one hook call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEvent {
    /// The agent's session (`session_id`).
    pub session: String,
    /// The subagent it happened in, when not in the main agent.
    pub subagent: Option<SubagentRef>,
    pub cwd: Option<PathBuf>,
    pub kind: EventKind,
    /// What the user asked, of a prompt they wrote ([`title::asked`]).
    ///
    /// [`title::asked`]: crate::title::asked
    pub prompt: Option<String>,
    /// The numbers of gf's messages in a prompt ([`mail::numbers`]). `None`
    /// when they cannot be told from it.
    ///
    /// [`mail::numbers`]: crate::mail::numbers
    pub messages: Option<Vec<u64>>,
    /// The tool call it is about (`tool_use_id`).
    pub call: Option<String>,
    /// Of a session that starts or ends, whether the agent's program goes on
    /// from one to another there (`/clear`); `None` when it does not tell.
    pub same_program: Option<bool>,
    /// Of a turn that ended, what it started in the background and still
    /// runs, in the agent's words. Also empty when the agent does not tell:
    /// only Claude Code does (`background_tasks`).
    pub background: Vec<String>,
    /// When the bridge sent it (Unix nanoseconds, [`Envelope::sent`]), to
    /// tell an event that arrived late; `None` when not known.
    ///
    /// [`Envelope::sent`]: crate::transport::Envelope::sent
    pub sent: Option<u64>,
}

/// Which subagent (`agent_id`, `agent_type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRef {
    pub id: String,
    /// What kind it is (`general-purpose`, `explorer` …), when told.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    SessionStarted,
    PromptSubmitted,
    ToolStarted(Tool),
    ToolFinished(Tool),
    ToolFailed(Tool),
    /// It waits for the user to allow a tool (the tool, when told).
    PermissionAsked(Option<Tool>),
    /// A notice that it waits for the user on something else: a dialog of
    /// its own or of an MCP server (what the notice says).
    InputAsked(Option<String>),
    /// The user answered what it waited for.
    Answered,
    SubagentStarted,
    SubagentStopped {
        message: Option<String>,
    },
    /// The turn ended; the agent waits for the next prompt.
    TurnEnded {
        message: Option<String>,
    },
    /// It stopped until what it runs in the background is done, and goes on
    /// by itself then: the turn is not over.
    TurnPaused,
    /// The turn was cut short: it ended, and what it ran in the background
    /// did not report that it stopped.
    TurnAborted(Abort),
    SessionEnded,
}

impl EventKind {
    /// Its name for logs, without what the agent wrote.
    pub fn name(&self) -> &'static str {
        match self {
            Self::SessionStarted => "session started",
            Self::PromptSubmitted => "prompt",
            Self::ToolStarted(_) => "tool started",
            Self::ToolFinished(_) => "tool finished",
            Self::ToolFailed(_) => "tool failed",
            Self::PermissionAsked(_) => "permission asked",
            Self::InputAsked(_) => "input asked",
            Self::Answered => "answered",
            Self::SubagentStarted => "subagent started",
            Self::SubagentStopped { .. } => "subagent stopped",
            Self::TurnEnded { .. } => "turn ended",
            Self::TurnPaused => "turn paused",
            Self::TurnAborted(Abort::Failed(_)) => "turn failed",
            Self::TurnAborted(_) => "turn aborted",
            Self::SessionEnded => "session ended",
        }
    }
}

/// Why a turn was cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Abort {
    /// The user stopped it.
    ByUser,
    /// It could not go on: an API error, a usage limit.
    Failed(Failure),
    /// The agent does not say which of these it was.
    Unknown,
}

/// What an agent tells of the error that ended its turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    /// Its kind, in the agent's words (`rate_limit`).
    pub kind: Option<String>,
    /// Its text, as the agent shows it. Of a usage limit, only this says when
    /// it lifts (Claude Code 2.1.358).
    pub text: Option<String>,
}

impl Failure {
    /// One with these words of the agent's.
    pub fn new(kind: Option<&str>, text: Option<&str>) -> Self {
        let clipped = |s: &str| clip(s.trim(), MESSAGE_CHARS);
        Self {
            kind: kind.map(clipped),
            text: text.map(clipped),
        }
    }
}

/// A tool call, as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    /// Its name (`Edit`, `Bash`).
    pub name: String,
    /// Its name and what it acts on: `Edit src/x.rs`, `Bash cargo test`.
    pub summary: String,
    /// Files it writes, when its input says (absolute when `cwd` is known).
    pub files: Vec<PathBuf>,
    /// It starts a subagent.
    pub spawns: bool,
    /// What it asks the user, for a tool that is a question.
    pub question: Option<String>,
}

impl Tool {
    /// The tool an agent asks for in a line of its own words:
    /// `Approve Bash: cargo test` (Antigravity CLI's status report).
    pub fn asked_for(line: &str) -> Self {
        let line = first_line(line);
        // Any other line is a question of the agent's own ("Trust this
        // folder?").
        let tool = line.strip_prefix("Approve ");
        let question = tool.is_none().then(|| line.to_owned());
        let line = tool.unwrap_or(line);
        let (name, subject) = line.split_once(": ").unwrap_or((line, ""));
        Self {
            name: name.to_owned(),
            summary: clip(format!("{name} {subject}").trim_end(), SUMMARY_CHARS),
            files: Vec::new(),
            spawns: false,
            question,
        }
    }
}

/// Notices of a dialog that waits for the user: an MCP server's form or
/// link, and what the agent itself has to ask.
const INPUT_NOTICES: [&str; 3] = [
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

/// Reads one hook input. `None` for events gf does not use or JSON that is
/// not a hook input.
pub fn parse(provider: &Provider, payload: &[u8]) -> Option<AgentEvent> {
    let mut raw: Value = serde_json::from_slice(payload).ok()?;
    if provider.key == "antigravity" {
        raw = antigravity::common(&raw)?;
    }
    // Codex can import Claude Code's hooks into its own settings, gf's
    // included, and then reports every event a second time as Claude's.
    if provider.key == "claude" && from_codex(&raw) {
        return None;
    }
    let name = raw.get("hook_event_name")?.as_str()?;
    // Copilot keeps its own camelCase on some events (`Notification`).
    let mut session = field(&raw, "session_id", "sessionId")?.to_owned();
    let cwd = text(&raw, "cwd").map(PathBuf::from);
    let subagent = field(&raw, "agent_id", "agentId").map(|id| SubagentRef {
        id: id.to_owned(),
        kind: field(&raw, "agent_type", "agentType").map(str::to_owned),
    });
    // Copilot runs a subagent as a session of its own, named by its id:
    // its events belong to the session that started it.
    if let Some(sub) = &subagent
        && sub.id == session
        && let Some(parent) = field(&raw, "parent_agent_id", "parentAgentId")
    {
        session = parent.to_owned();
    }
    let ev = &provider.events;
    let is = |names: &[&str]| names.contains(&name);
    let tool = || tool(provider, &raw, cwd.as_deref());
    let message = || text(&raw, "last_assistant_message").map(|m| clip(m, MESSAGE_CHARS));
    let kind = if is(ev.session_start) {
        EventKind::SessionStarted
    } else if is(ev.prompt) {
        EventKind::PromptSubmitted
    } else if is(ev.tool_start) {
        EventKind::ToolStarted(tool()?)
    } else if is(ev.tool_end) {
        EventKind::ToolFinished(tool()?)
    } else if is(ev.tool_failure) {
        EventKind::ToolFailed(tool()?)
    } else if is(ev.permission) {
        EventKind::PermissionAsked(tool())
    } else if is(ev.notification) {
        // Only what waits for the user; other notices (idle, auth) say
        // nothing the other events do not.
        let notice = field(&raw, "notification_type", "notificationType")?.to_ascii_lowercase();
        if notice.contains("permission") {
            EventKind::PermissionAsked(tool())
        } else if INPUT_NOTICES.contains(&notice.as_str()) {
            EventKind::InputAsked(text(&raw, "message").map(|m| clip(m, SUMMARY_CHARS)))
        } else {
            return None;
        }
    } else if is(ev.subagent_start) {
        EventKind::SubagentStarted
    } else if is(ev.subagent_stop) {
        EventKind::SubagentStopped { message: message() }
    } else if is(ev.turn_end) {
        EventKind::TurnEnded { message: message() }
    } else if is(ev.turn_abort) {
        EventKind::TurnAborted(abort(provider, name, &raw))
    } else if is(ev.session_end) {
        EventKind::SessionEnded
    } else {
        return None;
    };
    let kind = if provider.key == "antigravity" {
        antigravity::kind(kind, &raw, subagent.is_some())?
    } else {
        kind
    };
    let prompt = text(&raw, "prompt").filter(|_| kind == EventKind::PromptSubmitted);
    // Some agents show a long paste as `[Pasted …]`.
    let messages = prompt
        .map(crate::mail::numbers)
        .filter(|numbers| !numbers.is_empty() || !prompt.is_some_and(|p| p.contains("[Paste")));
    let prompt = prompt.and_then(crate::title::asked);
    let same_program = match kind {
        EventKind::SessionStarted => match text(&raw, "source") {
            Some("clear") => Some(true),
            Some("startup") => Some(false),
            // `resume` is a command line as well as a command.
            _ => None,
        },
        EventKind::SessionEnded => match text(&raw, "reason") {
            Some("clear" | "resume") => Some(true),
            Some("prompt_input_exit" | "logout") => Some(false),
            _ => None,
        },
        _ => None,
    };
    let background = match kind {
        EventKind::TurnEnded { .. } => still_running(&raw),
        _ => Vec::new(),
    };
    // A subagent's own start and stop events carry its id; so do the tool
    // calls made inside it.
    Some(AgentEvent {
        session,
        subagent,
        cwd,
        kind,
        prompt,
        messages,
        call: field(&raw, "tool_use_id", "toolUseId").map(str::to_owned),
        same_program,
        background,
        sent: None,
    })
}

/// What a `Stop` says still runs in the background.
fn still_running(raw: &Value) -> Vec<String> {
    let tasks = raw.get("background_tasks").and_then(Value::as_array);
    let tasks = tasks.into_iter().flatten();
    tasks
        .filter(|task| text(task, "status") == Some("running"))
        .map(|task| {
            let words = ["description", "command", "type"];
            let words = words.into_iter().find_map(|key| text(task, key));
            clip(words.unwrap_or("a task").trim(), SUMMARY_CHARS)
        })
        .collect()
}

/// Why the turn ended that the event `name` calls cut short.
fn abort(provider: &Provider, name: &str, raw: &Value) -> Abort {
    if name == "StopFailure" {
        // Its "last message" is the text of the error, not the agent's.
        let shown = text(raw, "last_assistant_message").or_else(|| text(raw, "error_details"));
        return Abort::Failed(Failure::new(text(raw, "error"), shown));
    }
    // Codex sends its `Interrupt` only for the user's; Claude Code also for
    // a hook, a service or another session that stops the turn.
    if provider.key == crate::provider::CODEX.key || text(raw, "source") == Some("user") {
        Abort::ByUser
    } else {
        Abort::Unknown
    }
}

/// Whether Codex wrote this hook input: it names turns, and its transcripts
/// are `rollout-<time>-<id>.jsonl`, or null for a session it does not keep
/// (Claude Code always names one).
fn from_codex(raw: &Value) -> bool {
    text(raw, "turn_id").is_some()
        || raw.get("transcript_path").is_some_and(Value::is_null)
        || text(raw, "transcript_path")
            .and_then(|p| p.rsplit(['/', '\\']).next())
            .is_some_and(|file| file.starts_with("rollout-"))
}

fn text<'a>(raw: &'a Value, key: &str) -> Option<&'a str> {
    raw.get(key)?.as_str().filter(|s| !s.is_empty())
}

/// A field under its Claude Code name, or the camelCase one.
fn field<'a>(raw: &'a Value, key: &str, camel: &str) -> Option<&'a str> {
    text(raw, key).or_else(|| text(raw, camel))
}

fn tool(provider: &Provider, raw: &Value, cwd: Option<&Path>) -> Option<Tool> {
    let name = text(raw, "tool_name")?;
    let input = raw.get("tool_input").unwrap_or(&Value::Null);
    let tools = &provider.tools;
    let mut files = Vec::new();
    if tools.writes.contains(&name)
        && let Some(path) = path_in(input)
    {
        files.push(absolute(path, cwd));
    }
    if tools.patches.contains(&name) {
        files.extend(patch_files(input).map(|p| absolute(p, cwd)));
    }
    let spawns = tools.spawns.contains(&name);
    let question = tools
        .questions
        .contains(&name)
        .then(|| text(input.get("questions")?.get(0)?, "question"))
        .flatten()
        .map(|q| clip(first_line(q), SUMMARY_CHARS));
    let subject = if let Some(question) = &question {
        Some(question.clone())
    } else if spawns {
        ["description", "task_name", "name"]
            .iter()
            .find_map(|k| text(input, k))
            .map(str::to_owned)
    } else {
        // A patch names its files only in its text, which may sit under
        // `command` like a shell's.
        patch_files(input)
            .next()
            .filter(|_| tools.patches.contains(&name))
            .map(str::to_owned)
            .or_else(|| subject(input, cwd))
    };
    let summary = match subject {
        Some(s) => clip(&format!("{name} {}", first_line(&s)), SUMMARY_CHARS),
        None => name.to_owned(),
    };
    Some(Tool {
        name: name.to_owned(),
        summary,
        files,
        spawns,
        question,
    })
}

/// What a tool acts on: a file (relative to `cwd` when inside it), a
/// command, a search, a link.
fn subject(input: &Value, cwd: Option<&Path>) -> Option<String> {
    if let Some(path) = path_in(input) {
        let path = Path::new(path);
        let shown = cwd.and_then(|c| path.strip_prefix(c).ok()).unwrap_or(path);
        return Some(shown.to_string_lossy().replace('\\', "/"));
    }
    if let Some(command) = input.get("command") {
        return match command {
            Value::String(s) => Some(s.clone()),
            // `["bash", "-lc", "cargo test"]`: the last word is the script.
            Value::Array(words) => words.last().and_then(Value::as_str).map(str::to_owned),
            _ => None,
        };
    }
    ["pattern", "query", "url", "description"]
        .iter()
        .find_map(|k| text(input, k))
        .map(str::to_owned)
}

fn path_in(input: &Value) -> Option<&str> {
    ["file_path", "notebook_path", "absolute_path", "path"]
        .iter()
        .find_map(|k| text(input, k))
}

/// Files named by an `apply_patch` input (`*** Add File: x` …).
fn patch_files(input: &Value) -> impl Iterator<Item = &str> {
    let patch = match input {
        Value::String(s) => Some(s.as_str()),
        _ => ["input", "patch", "command"]
            .iter()
            .find_map(|k| text(input, k)),
    };
    patch.into_iter().flat_map(|p| {
        p.lines().filter_map(|line| {
            ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
                .iter()
                .find_map(|head| line.strip_prefix(head))
                .map(str::trim)
        })
    })
}

fn absolute(path: &str, cwd: Option<&Path>) -> PathBuf {
    match cwd {
        Some(cwd) => cwd.join(path),
        None => PathBuf::from(path),
    }
}

fn first_line(s: &str) -> &str {
    s.trim().lines().next().unwrap_or_default()
}

/// What the agent said last, from the hook input that ends its turn: all of
/// it, where the event keeps the start ([`parse`]). Whoever passes it on says
/// so when they cut it.
pub fn last_answer(payload: &[u8]) -> Option<String> {
    let raw: Value = serde_json::from_slice(payload).ok()?;
    let answer = raw["last_assistant_message"].as_str()?.trim();
    (!answer.is_empty()).then(|| answer.to_owned())
}

/// Where to look for the answer when the hook input does not hold it:
/// Copilot only names the log of its session.
pub fn answer_log(provider: &Provider, payload: &[u8]) -> Option<PathBuf> {
    if provider.key != crate::provider::COPILOT.key {
        return None;
    }
    let raw: Value = serde_json::from_slice(payload).ok()?;
    field(&raw, "transcript_path", "transcriptPath").map(PathBuf::from)
}

/// What Copilot said last in its session's log, given the end of that log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub answer: Option<String>,
    /// The log got as far as the end of the turn: no later answer follows.
    pub complete: bool,
}

/// Reads the last turn in `log`, whose first line may be cut.
pub fn logged_answer(log: &[u8]) -> Logged {
    let mut last = Logged {
        answer: None,
        complete: false,
    };
    for line in log.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let data = &entry["data"];
        match entry["type"].as_str() {
            Some("user.message") => {
                last = Logged {
                    answer: None,
                    complete: false,
                }
            }
            // One of a subagent names the call that started it.
            Some("assistant.message") if data["parentToolCallId"].is_null() => {
                let text = data["content"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    last.answer = Some(text.to_owned());
                }
            }
            Some("hook.start") if data["hookType"] == "agentStop" => last.complete = true,
            _ => {}
        }
    }
    last
}

/// At most `max` characters, ending in `…` when cut.
pub(crate) fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max.saturating_sub(1)) {
        Some((end, _)) if s[end..].chars().nth(1).is_some() => format!("{}…", &s[..end]),
        _ => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ANTIGRAVITY, CLAUDE, CODEX, COPILOT};
    use serde_json::json;

    #[test]
    fn the_last_answer_is_given_whole() {
        let answer = |text: &str| {
            last_answer(
                json!({"last_assistant_message": text})
                    .to_string()
                    .as_bytes(),
            )
        };
        assert_eq!(answer(" done\n").as_deref(), Some("done"));
        assert_eq!(answer(" "), None);
        assert_eq!(last_answer(b"{}"), None);
        let long = "가".repeat(9000);
        assert_eq!(answer(&long), Some(long));
    }

    #[test]
    fn a_turns_end_tells_what_still_runs() {
        let end = |tasks: Value| {
            let raw = json!({"session_id": "s", "hook_event_name": "Stop",
                "background_tasks": tasks});
            let event = parse(&CLAUDE, raw.to_string().as_bytes()).expect("an event");
            event.background
        };
        // As Claude Code 2.1.358 sends it.
        let task = json!({"id": "b6rsy2zex", "type": "shell", "status": "running",
            "description": "Run slow.py", "command": "python3 slow.py 12"});
        let done = json!({"id": "b", "type": "shell", "status": "completed"});
        let bare = json!({"id": "c", "type": "shell", "status": "running"});
        assert_eq!(end(json!([task, done, bare])), ["Run slow.py", "shell"]);
        assert!(end(json!([])).is_empty());
        assert!(end(Value::Null).is_empty());
    }

    #[test]
    fn copilots_answer_is_read_from_its_log() {
        let stop = json!({"transcript_path": "/s/events.jsonl", "stop_reason": "end_turn"});
        let stop = stop.to_string();
        assert_eq!(
            answer_log(&COPILOT, stop.as_bytes()),
            Some(PathBuf::from("/s/events.jsonl"))
        );
        assert_eq!(answer_log(&CLAUDE, stop.as_bytes()), None);

        let said = |text: &str, parent: Value| {
            json!({"type": "assistant.message",
                   "data": {"content": text, "parentToolCallId": parent}})
        };
        let user = json!({"type": "user.message", "data": {"content": "x"}});
        let end = json!({"type": "hook.start", "data": {"hookType": "agentStop"}});
        let log = |entries: &[Value]| {
            let lines: Vec<_> = entries.iter().map(Value::to_string).collect();
            logged_answer(format!("cut\"}}\n{}\n", lines.join("\n")).as_bytes())
        };
        let own = |text| said(text, Value::Null);
        let done = log(&[
            user.clone(),
            own("First I look."),
            said("a subagent's", json!("call_1")),
            own("Done."),
            own(""),
            end.clone(),
        ]);
        assert_eq!(
            (done.answer.as_deref(), done.complete),
            (Some("Done."), true)
        );
        let long = "가".repeat(9000);
        let whole = log(&[user.clone(), own(&long)]);
        assert_eq!(whole.answer.as_ref(), Some(&long));
        // Not the answer of the turn before.
        let next = log(&[user.clone(), own("Old."), end, user]);
        assert_eq!((next.answer, next.complete), (None, false));
    }

    fn event(provider: &Provider, raw: Value) -> Option<AgentEvent> {
        parse(provider, raw.to_string().as_bytes())
    }

    fn base(name: &str) -> Value {
        json!({"session_id": "s", "cwd": "/work/repo", "hook_event_name": name})
    }

    fn with(mut raw: Value, extra: Value) -> Value {
        for (k, v) in extra.as_object().expect("object") {
            raw[k] = v.clone();
        }
        raw
    }

    #[test]
    fn a_write_names_its_file_and_its_summary_is_relative() {
        let raw = with(
            base("PreToolUse"),
            json!({"tool_name": "Write", "tool_input": {"file_path": "/work/repo/src/a.rs", "content": "x"}}),
        );
        let Some(EventKind::ToolStarted(tool)) = event(&CLAUDE, raw).map(|e| e.kind) else {
            panic!("tool start");
        };
        assert_eq!(tool.summary, "Write src/a.rs");
        assert_eq!(tool.files, [PathBuf::from("/work/repo/src/a.rs")]);
        assert!(!tool.spawns);
    }

    #[test]
    fn a_shell_command_shows_its_first_line_and_names_no_file() {
        let raw = with(
            base("PreToolUse"),
            json!({"tool_name": "Bash", "tool_input": {"command": "cargo test\n--all"}}),
        );
        let Some(EventKind::ToolStarted(tool)) = event(&CODEX, raw).map(|e| e.kind) else {
            panic!("tool start");
        };
        assert_eq!(tool.summary, "Bash cargo test");
        assert!(tool.files.is_empty());
    }

    #[test]
    fn a_patch_names_every_file_it_touches() {
        let patch =
            "*** Begin Patch\n*** Update File: a.rs\n@@\n*** Add File: b/c.rs\n+x\n*** End Patch";
        let raw = with(
            base("PostToolUse"),
            json!({"tool_name": "apply_patch", "tool_input": {"input": patch}}),
        );
        let Some(EventKind::ToolFinished(tool)) = event(&CODEX, raw).map(|e| e.kind) else {
            panic!("tool end");
        };
        assert_eq!(
            tool.files,
            [
                PathBuf::from("/work/repo/a.rs"),
                PathBuf::from("/work/repo/b/c.rs")
            ]
        );
    }

    #[test]
    fn a_patch_under_command_is_named_by_its_file() {
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n*** End Patch";
        let raw = with(
            base("PreToolUse"),
            json!({"tool_name": "apply_patch", "tool_input": {"command": patch}}),
        );
        let Some(EventKind::ToolStarted(tool)) = event(&CODEX, raw).map(|e| e.kind) else {
            panic!("tool start");
        };
        assert_eq!(tool.summary, "apply_patch src/a.rs");
        assert_eq!(tool.files, [PathBuf::from("/work/repo/src/a.rs")]);
    }

    #[test]
    fn only_permission_notices_count() {
        let asks = with(
            base("Notification"),
            json!({"notification_type": "permission_prompt", "message": "Claude needs your permission"}),
        );
        assert_eq!(
            event(&CLAUDE, asks).map(|e| e.kind),
            Some(EventKind::PermissionAsked(None))
        );
        let idle = with(
            base("Notification"),
            json!({"notification_type": "idle_prompt"}),
        );
        assert_eq!(event(&CLAUDE, idle), None);
        for kind in [
            "agent_needs_input",
            "elicitation_dialog",
            "elicitation_url_dialog",
        ] {
            let raw = with(
                base("Notification"),
                json!({"notification_type": kind, "message": "Pick a repository"}),
            );
            assert_eq!(
                event(&CLAUDE, raw).map(|e| e.kind),
                Some(EventKind::InputAsked(Some("Pick a repository".into()))),
                "{kind}"
            );
        }
    }

    // As Claude Code 2.1.356 sends them.
    #[test]
    fn claude_tells_of_an_interrupt_a_denial_and_a_question() {
        let interrupt = with(
            base("Interrupt"),
            json!({"source": "user", "reason": "permission_denied"}),
        );
        assert_eq!(
            event(&CLAUDE, interrupt).map(|e| e.kind),
            Some(EventKind::TurnAborted(Abort::ByUser))
        );
        // A hook or a service stopped it, or nobody says who.
        for more in [json!({"source": "system", "reason": "other"}), json!({})] {
            assert_eq!(
                event(&CLAUDE, with(base("Interrupt"), more)).map(|e| e.kind),
                Some(EventKind::TurnAborted(Abort::Unknown))
            );
        }
        // Codex says so in its documentation, not in the event.
        assert_eq!(
            event(&CODEX, base("Interrupt")).map(|e| e.kind),
            Some(EventKind::TurnAborted(Abort::ByUser))
        );
        let denied = with(
            base("PermissionDenied"),
            json!({"tool_name": "Bash", "tool_input": {"command": "rm x"}, "reason": "no"}),
        );
        assert!(matches!(
            event(&CLAUDE, denied).map(|e| e.kind),
            Some(EventKind::ToolFailed(tool)) if tool.summary == "Bash rm x"
        ));
        let question = with(
            base("PermissionRequest"),
            json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [
                {"question": "Which one?\nMore", "header": "Pick", "options": []}
            ]}}),
        );
        let Some(EventKind::PermissionAsked(Some(tool))) = event(&CLAUDE, question).map(|e| e.kind)
        else {
            panic!("a question");
        };
        assert_eq!(tool.question.as_deref(), Some("Which one?"));
        assert_eq!(tool.summary, "AskUserQuestion Which one?");
    }

    // As Claude Code 2.1.358 sends them when the API answers 429 or 400.
    #[test]
    fn a_turn_that_failed_is_not_one_that_the_user_stopped() {
        let failed = |more: Value| match event(&CLAUDE, with(base("StopFailure"), more))?.kind {
            EventKind::TurnAborted(Abort::Failed(failure)) => Some((failure.kind, failure.text)),
            _ => None,
        };
        let limit = "You've hit your 5-hour limit · resets 1:26am (Asia/Seoul)";
        assert_eq!(
            failed(json!({"error": "rate_limit", "last_assistant_message": limit})),
            Some((Some("rate_limit".into()), Some(limit.into())))
        );
        assert_eq!(
            failed(json!({"error": "unknown", "error_details": "400 bad thing"})),
            Some((Some("unknown".into()), Some("400 bad thing".into())))
        );
        assert_eq!(failed(json!({})), Some((None, None)));
        let long = failed(json!({"last_assistant_message": "x".repeat(9000)}));
        let text = long.and_then(|(_, text)| text).expect("a text");
        assert_eq!(text.chars().count(), MESSAGE_CHARS);
    }

    #[test]
    fn a_codex_event_from_an_imported_claude_hook_is_skipped() {
        let start = with(
            base("SessionStart"),
            json!({"transcript_path": "/Users/me/.codex/sessions/2026/12/05/rollout-2026-12-05T09-22-44-01a2.jsonl"}),
        );
        let stop = with(
            base("Stop"),
            json!({"turn_id": "t", "transcript_path": null}),
        );
        let unkept = with(base("SessionStart"), json!({"transcript_path": null}));
        for raw in [start, stop, unkept] {
            assert_eq!(event(&CLAUDE, raw.clone()), None);
            assert!(event(&CODEX, raw.clone()).is_some());
            // Codex imports no other agent's hooks: these are its own.
            assert!(event(&COPILOT, raw).is_some());
        }
    }

    // As Antigravity CLI 1.6.4 sends them.
    #[test]
    fn antigravity_input_reads_like_the_others() {
        let hook = |name: &str, extra: Value| {
            let common = json!({
                "conversationId": "c", "rootConversationId": "c", "cwd": "/work/repo",
                "hookEventName": name, "lastUserInput": "fix it",
                "transcriptPath": "/h/.gemini/antigravity-cli/brain/c/transcript.jsonl",
            });
            with(common, extra)
        };
        let kind = |raw| event(&ANTIGRAVITY, raw).map(|e| e.kind);
        let call = |name: &str, args: Value| json!({"toolCall": {"name": name, "args": args}});

        let edit = hook(
            "PreToolUse",
            call(
                "edit_file",
                json!({"Path": "/work/repo/src/a.rs", "Target": "x"}),
            ),
        );
        let Some(EventKind::ToolStarted(tool)) = kind(edit) else {
            panic!("tool start");
        };
        assert_eq!(tool.summary, "edit_file src/a.rs");
        assert_eq!(tool.files, [PathBuf::from("/work/repo/src/a.rs")]);
        let mut failed = hook(
            "PostToolUse",
            call(
                "run_command",
                json!({"CommandLine": "cargo test", "toolSummary": "Test"}),
            ),
        );
        failed["error"] = "no".into();
        assert!(matches!(
            kind(failed),
            Some(EventKind::ToolFailed(tool)) if tool.summary == "run_command cargo test"
        ));

        let prompt = event(
            &ANTIGRAVITY,
            hook("PreInvocation", json!({"invocationNum": 0})),
        );
        assert_eq!(prompt.and_then(|e| e.prompt).as_deref(), Some("fix it"));
        let again = hook("PreInvocation", json!({"invocationNum": 1}));
        assert_eq!(kind(again), None);

        let stop = |reason: &str, idle: bool| {
            kind(hook(
                "Stop",
                json!({"terminationReason": reason, "fullyIdle": idle}),
            ))
        };
        assert_eq!(
            stop("NO_TOOL_CALL", true),
            Some(EventKind::TurnEnded { message: None })
        );
        assert_eq!(stop("NO_TOOL_CALL", false), Some(EventKind::TurnPaused));
        assert_eq!(
            stop("USER_CANCELED", true),
            Some(EventKind::TurnAborted(Abort::ByUser))
        );
        let error = json!({"terminationReason": "ERROR", "error": "no quota", "fullyIdle": true});
        assert_eq!(
            kind(hook("Stop", error)),
            Some(EventKind::TurnAborted(Abort::Failed(Failure {
                kind: None,
                text: Some("no quota".into()),
            })))
        );

        // The app and the IDE run the same hooks.
        for app in ["antigravity", "antigravity-ide"] {
            let path = format!("/h/.gemini/{app}/brain/c/transcript.jsonl");
            assert_eq!(
                kind(hook("SessionStart", json!({"transcriptPath": path}))),
                None
            );
        }
    }

    #[test]
    fn a_tool_is_read_from_the_line_that_asks_for_it() {
        let summary = |line| Tool::asked_for(line).summary;
        assert_eq!(summary("Approve Bash: touch a: b"), "Bash touch a: b");
        assert_eq!(summary("Trust this folder?"), "Trust this folder?");
        let question = |line| Tool::asked_for(line).question;
        assert_eq!(question("Approve Bash: touch a: b"), None);
        assert!(question("Trust this folder?").is_some(), "no tool");
    }

    #[test]
    fn unknown_events_and_garbage_are_skipped() {
        assert_eq!(event(&CLAUDE, base("PreCompact")), None);
        assert_eq!(parse(&CLAUDE, b"not json"), None);
        assert_eq!(event(&CLAUDE, json!({"hook_event_name": "Stop"})), None);
    }

    #[test]
    fn long_text_is_clipped_on_a_character() {
        assert_eq!(clip("한글입니다", 3), "한글…");
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("abcd", 3), "ab…");
    }
}
