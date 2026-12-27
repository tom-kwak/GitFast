//! Replays hook inputs captured from real agents (P0) through the parser
//! and the session.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gf_agent::provider::{self, Provider};
use gf_agent::{Activity, EventKind, Session, event};

fn replay(provider: &'static Provider) -> (Vec<EventKind>, Session) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hooks")
        .join(provider.key);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fixtures")
        .map(|e| e.expect("entry").path())
        .collect();
    files.sort();
    let now = Instant::now();
    let mut kinds = Vec::new();
    let mut session: Option<Session> = None;
    for file in files {
        let bytes = std::fs::read(&file).expect("read fixture");
        let event =
            event::parse(provider, &bytes).unwrap_or_else(|| panic!("{} is read", file.display()));
        match &mut session {
            Some(s) => {
                s.apply(&event, now);
            }
            None => session = Some(Session::new(provider, &event, now)),
        }
        kinds.push(event.kind);
    }
    (kinds, session.expect("events"))
}

#[test]
fn a_claude_session_with_a_subagent() {
    let (kinds, session) = replay(&provider::CLAUDE);
    let EventKind::ToolStarted(write) = &kinds[2] else {
        panic!("{:?}", kinds[2]);
    };
    assert_eq!(write.summary, "Write notes.txt");
    assert_eq!(write.files, [PathBuf::from("/work/repo/notes.txt")]);
    let EventKind::ToolStarted(spawn) = &kinds[4] else {
        panic!("{:?}", kinds[4]);
    };
    assert!(spawn.spawns);
    assert_eq!(spawn.summary, "Agent Read notes.txt and reply with content");
    assert_eq!(session.activity, Activity::Ended);
    assert_eq!(session.subagents.len(), 1);
    let sub = &session.subagents[0];
    assert_eq!(sub.kind.as_deref(), Some("general-purpose"));
    assert_eq!(sub.message.as_deref(), Some("hello"));
}

#[test]
fn claude_keeps_the_permission_request_details_until_the_tool_finishes() {
    let parse = |payload: &[u8]| event::parse(&provider::CLAUDE, payload).expect("Claude hook");
    let start = parse(include_bytes!(
        "fixtures/claude-permission/00-PreToolUse.json"
    ));
    let request = parse(include_bytes!(
        "fixtures/claude-permission/01-PermissionRequest.json"
    ));
    let notice = parse(include_bytes!(
        "fixtures/claude-permission/02-Notification.json"
    ));
    let finish = parse(include_bytes!(
        "fixtures/claude-permission/03-PostToolUse.json"
    ));
    let stop = parse(include_bytes!("fixtures/claude-permission/04-Stop.json"));
    let now = Instant::now();
    let later = now + std::time::Duration::from_secs(6);

    // The bridge can miss PreToolUse. PermissionRequest still names the tool.
    for first in [&start, &request] {
        let mut session = Session::new(&provider::CLAUDE, first, now);
        session.apply(&request, now);
        assert_eq!(session.status(), "asks to run Write approval.txt");
        assert!(!session.apply(&notice, later));
        assert_eq!(session.status(), "asks to run Write approval.txt");
        assert_eq!(session.since, now);
        session.apply(&finish, later);
        assert_eq!(session.activity, Activity::Working);
        session.apply(&stop, later);
        assert_eq!(session.activity, Activity::Waiting);
    }
}

#[test]
fn a_codex_interrupt_clears_a_pending_request() {
    let start = include_bytes!("fixtures/codex-permission/00-PreToolUse.json");
    let request = include_bytes!("fixtures/codex-permission/01-PermissionRequest.json");
    let interrupt = include_bytes!("fixtures/codex-permission/02-Interrupt.json");
    let parse = |payload: &[u8]| event::parse(&provider::CODEX, payload).expect("Codex hook");
    let now = Instant::now();
    let mut session = Session::new(&provider::CODEX, &parse(start), now);
    session.apply(&parse(request), now);
    assert_eq!(
        session.status(),
        "asks to run Bash printf gf-permission-probe"
    );
    session.apply(&parse(interrupt), now);
    assert_eq!(session.activity, Activity::Waiting);
    assert!(session.tool.is_none());
}

#[test]
fn a_codex_session_with_a_subagent() {
    let (kinds, session) = replay(&provider::CODEX);
    let EventKind::ToolStarted(shell) = &kinds[2] else {
        panic!("{:?}", kinds[2]);
    };
    assert_eq!(shell.summary, "Bash printf '%s' hello > codex.txt");
    assert!(shell.files.is_empty(), "Codex wrote with the shell");
    let EventKind::ToolStarted(spawn) = &kinds[4] else {
        panic!("{:?}", kinds[4]);
    };
    assert!(spawn.spawns);
    assert_eq!(spawn.summary, "collaborationspawn_agent read_file");
    assert_eq!(session.activity, Activity::Ended);
    assert_eq!(session.subagents.len(), 1);
    assert_eq!(session.subagents[0].kind.as_deref(), Some("default"));
}

#[test]
fn a_copilot_session_with_a_subagent() {
    let (kinds, session) = replay(&provider::COPILOT);
    let EventKind::ToolStarted(edit) = &kinds[2] else {
        panic!("{:?}", kinds[2]);
    };
    assert_eq!(edit.summary, "Edit copilot.txt", "named by its patch");
    assert_eq!(edit.files, [PathBuf::from("/work/repo/copilot.txt")]);
    let EventKind::ToolStarted(spawn) = &kinds[4] else {
        panic!("{:?}", kinds[4]);
    };
    assert!(spawn.spawns);
    assert_eq!(spawn.summary, "Agent Read README output");
    assert_eq!(session.activity, Activity::Ended);
    assert_eq!(session.id, "29037afb-4774-4f2b-a4f0-b42a7f3a8e02");
    assert_eq!(session.subagents.len(), 1);
    let sub = &session.subagents[0];
    assert_eq!(sub.kind.as_deref(), Some("general-purpose"));
    assert_eq!(sub.message.as_deref(), Some("hi"));
}

#[test]
fn a_copilot_subagent_belongs_to_the_session_that_started_it() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hooks/copilot");
    let parse = |name: &str| {
        let bytes = std::fs::read(dir.join(name)).expect("fixture");
        event::parse(&provider::COPILOT, &bytes).expect("Copilot hook")
    };
    let now = Instant::now();
    let mut session = Session::new(&provider::COPILOT, &parse("04-PreToolUse-Agent.json"), now);
    for name in [
        "05-UserPromptSubmit-subagent.json",
        "06-PreToolUse-Bash-subagent.json",
    ] {
        let event = parse(name);
        assert_eq!(event.session, session.id, "{name}");
        session.apply(&event, now);
    }
    assert_eq!(session.running_subagents(), 1);
    assert_eq!(session.status(), "Agent Read README output");
    session.apply(&parse("07-PostToolUse-Bash-subagent.json"), now);
    // The subagent's own Stop does not end the main agent's turn.
    session.apply(&parse("08-Stop-subagent.json"), now);
    assert_eq!(session.activity, Activity::Working);
    session.apply(&parse("09-SubagentStop-subagent.json"), now);
    assert_eq!(session.running_subagents(), 0);
    session.apply(&parse("11-Stop.json"), now);
    assert_eq!(session.activity, Activity::Waiting);
}

#[test]
fn an_antigravity_turn_goes_on_after_its_subagent() {
    let (kinds, session) = replay(&provider::ANTIGRAVITY);
    let EventKind::ToolStarted(spawn) = &kinds[2] else {
        panic!("{:?}", kinds[2]);
    };
    assert!(spawn.spawns);
    assert_eq!(spawn.summary, "invoke_subagent File Reader");
    assert!(kinds.contains(&EventKind::SubagentStarted));
    // It stopped for the subagent, and the prompt after that is no new one.
    assert!(kinds.contains(&EventKind::TurnPaused));
    let prompts = kinds.iter().filter(|k| **k == EventKind::PromptSubmitted);
    assert_eq!(prompts.count(), 3, "the user's, the subagent's, going on");
    assert_eq!(session.prompts(), 1);
    assert!(kinds.iter().any(|k| matches!(
        k,
        EventKind::PermissionAsked(Some(tool))
            if tool.question.as_deref() == Some("Which color do you like?")
    )));
    assert_eq!(session.activity, Activity::Waiting);
    assert_eq!(session.subagents.len(), 1);
    assert_eq!(session.running_subagents(), 0);
    assert!(
        session
            .prompt
            .is_some_and(|p| p.starts_with("Use invoke_subagent"))
    );
    assert_eq!(session.cwd, Some(PathBuf::from("/work/repo")));
}

#[test]
fn copilot_asks_through_its_notification() {
    let parse = |payload: &[u8]| event::parse(&provider::COPILOT, payload).expect("Copilot hook");
    let start = parse(include_bytes!(
        "fixtures/copilot-permission/00-PreToolUse.json"
    ));
    let notice = parse(include_bytes!(
        "fixtures/copilot-permission/01-Notification.json"
    ));
    let finish = parse(include_bytes!(
        "fixtures/copilot-permission/02-PostToolUse.json"
    ));
    let stop = parse(include_bytes!("fixtures/copilot-permission/03-Stop.json"));
    assert_eq!(notice.session, start.session, "camelCase sessionId");
    let now = Instant::now();
    let mut session = Session::new(&provider::COPILOT, &start, now);
    session.apply(&notice, now);
    assert_eq!(
        session.status(),
        "asks to run Bash touch made-by-copilot.txt"
    );
    session.apply(&finish, now);
    assert_eq!(session.activity, Activity::Working);
    session.apply(&stop, now);
    assert_eq!(session.activity, Activity::Waiting);
}

#[test]
fn every_agent_tells_what_the_user_asked_and_most_what_they_answered() {
    for (provider, asked, answer) in [
        (&provider::CLAUDE, "Use the Write tool", Some("done")),
        (&provider::CODEX, "Create codex.txt", Some("done")),
        // Copilot's Stop carries no answer.
        (&provider::COPILOT, "Write copilot.txt", None),
    ] {
        let (_, session) = replay(provider);
        // Not the task it gave its subagent.
        let prompt = session.prompt.as_deref().unwrap_or_default();
        assert!(prompt.starts_with(asked), "{}: {prompt}", provider.key);
        assert_eq!(session.message.as_deref(), answer, "{}", provider.key);
    }
}
