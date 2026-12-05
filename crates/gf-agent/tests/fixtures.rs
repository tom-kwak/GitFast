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
fn a_gemini_session_starts_and_ends() {
    let (kinds, session) = replay(&provider::GEMINI);
    assert_eq!(kinds, [EventKind::SessionStarted, EventKind::SessionEnded]);
    assert_eq!(session.activity, Activity::Ended);
}
