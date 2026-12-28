//! Agents that were open when gf ended are there again at the next start.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use gf_agent::role::{Assigned, TakenBy};

use super::agent_message_tests::stand_in;
use super::persist_tests::{boot, open_another, restore};
use super::ui_sweep::Ui;
use super::*;

const NOT_CONTINUED: &str = "agents from last time not continued";

/// gf with a program that stands in for Claude Code. Shells start work on a
/// runtime of their own: not inside a tokio test.
fn with_agents(test: impl AsyncFnOnce(&mut Gf)) {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let ui = Ui::open().await;
        let (bin, run) = stand_in("claude");
        let mut gf = Gf { ui, _bin: bin, run };
        gf.begin().await;
        test(&mut gf).await;
    });
}

struct Gf {
    ui: Ui,
    _bin: tempfile::TempDir,
    run: String,
}

impl Gf {
    /// What the start of gf reads, but for the tabs.
    async fn begin(&mut self) {
        self.ui.app.agent_starts.stand_in = Some(self.run.clone());
        let read = self.ui.app.load_agent_sessions();
        let _ = self.ui.finish(read).await;
        let left = self.ui.app.take_left_agents();
        let _ = self.ui.finish(left).await;
        let _ = self.ui.send(Message::AgentSocket(true)).await;
    }

    /// The gf that runs is gone without a word, and another one starts.
    async fn killed_and_started(&mut self) {
        self.ui.app = boot(&self.ui);
        self.begin().await;
        assert!(self.shells(0).is_empty(), "not before the tabs are back");
        restore(&mut self.ui).await;
    }

    async fn quit_and_started(&mut self) {
        let _ = self.ui.app.exit();
        self.killed_and_started().await;
    }

    /// Opens the agent of `session` in a new shell of the tab in front.
    async fn agent(&mut self, session: &str, transcript: Option<&Path>) -> u64 {
        let start = Message::Terminals(terminal::Message::Agent("claude"));
        let _ = self.ui.send(start).await;
        self.works_in_front(session, transcript).await
    }

    /// The agent in the shell in front gets a prompt.
    async fn works_in_front(&mut self, session: &str, transcript: Option<&Path>) -> u64 {
        let tab = self.ui.app.active;
        let shell = self.ui.app.tabs[tab].terminal.id().expect("a shell");
        self.until_it_runs(tab, shell).await;
        self.hook(shell, "UserPromptSubmit", session, transcript)
            .await;
        shell
    }

    async fn hook(&mut self, shell: u64, event: &str, session: &str, transcript: Option<&Path>) {
        let cwd = self.ui.app.tabs[self.ui.app.active].repo.cwd();
        let mut payload = serde_json::json!({
            "session_id": session,
            "hook_event_name": event,
            "prompt": "go",
            "cwd": cwd,
        });
        if let Some(transcript) = transcript {
            payload["transcript_path"] = serde_json::json!(transcript);
        }
        let event = gf_agent::transport::Envelope {
            provider: "claude".into(),
            terminal: Some(shell.to_string()),
            sent: None,
            payload: payload.to_string().into_bytes(),
        };
        let _ = self.ui.send(Message::Agent(event)).await;
    }

    async fn until_it_runs(&mut self, tab: usize, shell: u64) {
        // As the running app takes its output.
        self.ui.app.tabs[tab].terminal.drain(shell);
        let start = Instant::now();
        let runs = |gf: &Self| {
            let shell = gf.ui.app.tabs[tab].terminal.session(shell);
            let job = shell.expect("the shell").current_job();
            matches!(job, terminal::Job::Running(Some(program)) if program == "claude")
        };
        while !runs(self) {
            let terminal = &self.ui.app.tabs[tab].terminal;
            let job = terminal.session(shell).map(|s| s.current_job());
            assert!(start.elapsed() < Duration::from_secs(20), "runs {job:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.ui.send(Message::TerminalJobs).await;
    }

    /// The sessions open in a tab: which is in front, which beside another.
    fn shells(&self, tab: usize) -> Vec<(String, bool, bool)> {
        let Some(tab) = self.ui.app.tabs.get(tab) else {
            return Vec::new();
        };
        let open = tab.terminal.open_agents();
        open.map(|a| (a.session.to_owned(), a.front, a.beside))
            .collect()
    }

    fn not_continued(&self) -> usize {
        self.ui.app.log.notes_titled(NOT_CONTINUED)
    }
}

fn open(session: &str, front: bool, beside: bool) -> (String, bool, bool) {
    (session.to_owned(), front, beside)
}

/// A conversation in a file last written `ago`.
fn conversation(dir: &Path, name: &str, ago: Duration) -> PathBuf {
    let path = dir.join(name);
    let file = std::fs::File::create(&path).expect("file");
    file.set_modified(SystemTime::now() - ago).expect("time");
    path
}

#[test]
fn agents_come_back_in_their_tabs_as_they_were_after_gf_was_killed() {
    with_agents(async |gf| {
        gf.agent("s1", None).await;
        gf.agent("s2", None).await;
        let _ = gf.ui.send(Message::Key(Shortcut::SplitTerminal)).await;
        // By hand, in the split's new shell.
        let split = gf.ui.app.tabs[0].terminal.id().expect("a shell");
        let line = format!("{}\r", gf.run).into_bytes();
        let typed = iced_term::BackendCommand::Write(line);
        let typed = Message::Terminal(iced_term::Event::BackendCall(split, typed));
        let _ = gf.ui.send(typed).await;
        gf.works_in_front("s3", None).await;
        open_another(&mut gf.ui).await;
        gf.agent("s4", None).await;
        let _ = gf.ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let left = [gf.shells(0), gf.shells(1)];
        assert_eq!(left[0][2], open("s3", true, true));

        gf.killed_and_started().await;
        assert_eq!([gf.shells(0), gf.shells(1)], left);
        assert_eq!(gf.ui.app.active, 0);
        assert!(gf.ui.app.terminal_has_focus(), "as it was left");
        assert!(gf.ui.flash().contains("continued 4 agents"));
        assert_eq!(gf.not_continued(), 0);

        // Not asked for anything since, they come back once more.
        gf.quit_and_started().await;
        assert_eq!([gf.shells(0), gf.shells(1)], left);
    });
}

#[test]
fn agents_that_ended_or_had_no_prompt_do_not_come_back() {
    with_agents(async |gf| {
        let ended = gf.agent("ended", None).await;
        gf.hook(ended, "SessionEnd", "ended", None).await;
        let closed = gf.agent("closed", None).await;
        let _ = gf.ui.app.close_terminal(closed);
        // It says that it is there, but was asked nothing.
        let start = Message::Terminals(terminal::Message::Agent("claude"));
        let _ = gf.ui.send(start).await;
        let shell = gf.ui.app.tabs[0].terminal.id().expect("a shell");
        gf.hook(shell, "SessionStart", "silent", None).await;

        gf.quit_and_started().await;
        assert!(!gf.ui.app.tabs[0].terminal.has_shells());
        assert_eq!(gf.not_continued(), 0);
    });
}

#[test]
fn a_hidden_terminal_stays_behind_and_a_shell_opened_meanwhile_stays_in_front() {
    with_agents(async |gf| {
        gf.agent("s1", None).await;
        let _ = gf.ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(!gf.ui.app.tabs[0].terminal.visible());
        gf.quit_and_started().await;
        assert_eq!(gf.shells(0), [open("s1", true, false)]);
        assert!(!gf.ui.app.tabs[0].terminal.visible());

        // This time a shell is opened before the agents are looked at.
        gf.ui.app = boot(&gf.ui);
        gf.ui.app.agent_starts.stand_in = Some(gf.run.clone());
        restore(&mut gf.ui).await;
        let _ = gf.ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let own = gf.ui.app.tabs[0].terminal.id();
        gf.begin().await;
        assert_eq!(gf.shells(0), [open("s1", false, false)]);
        assert_eq!(gf.ui.app.tabs[0].terminal.id(), own);
        assert!(gf.ui.app.tabs[0].terminal.visible());
    });
}

#[test]
fn quitting_before_they_are_back_loses_none() {
    with_agents(async |gf| {
        gf.agent("s1", None).await;
        gf.ui.app = boot(&gf.ui);
        // The socket is not there yet: their hooks would not reach gf.
        let read = gf.ui.app.load_agent_sessions();
        let _ = gf.ui.finish(read).await;
        let left = gf.ui.app.take_left_agents();
        let _ = gf.ui.finish(left).await;
        restore(&mut gf.ui).await;
        assert!(!gf.ui.app.tabs[0].terminal.has_shells());

        gf.quit_and_started().await;
        assert_eq!(gf.shells(0), [open("s1", true, false)]);
    });
}

#[test]
fn a_session_that_went_on_outside_gf_or_is_gone_is_left_alone() {
    with_agents(async |gf| {
        let dir = tempfile::tempdir().expect("dir");
        let old = Duration::from_secs(3600);
        let files = ["moved", "gone", "rested"].map(|name| {
            (
                name,
                conversation(dir.path(), &format!("{name}.jsonl"), old),
            )
        });
        for (name, file) in &files {
            let shell = gf.agent(name, Some(file)).await;
            gf.hook(shell, "Stop", name, Some(file)).await;
        }
        // Prompted and at rest an hour ago, as far as gf knows.
        let hour = |ui: &mut Ui| {
            let history = Arc::make_mut(&mut ui.app.sessions.history);
            let mut past: Vec<_> = history.iter().cloned().collect();
            for record in &mut past {
                record.used -= 3600;
                record.seen = record.used + 60;
            }
            let hidden = Vec::new();
            *history = gf_agent::history::History::from_parts(past, hidden);
        };
        gf.ui.app = boot(&gf.ui);
        gf.begin().await;
        hour(&mut gf.ui);
        conversation(dir.path(), "moved.jsonl", Duration::from_secs(60));
        std::fs::remove_file(dir.path().join("gone.jsonl")).expect("remove");
        restore(&mut gf.ui).await;
        let there: Vec<_> = gf.shells(0).into_iter().map(|s| s.0).collect();
        assert_eq!(there, ["rested"]);
        assert_eq!(gf.not_continued(), 1);
        assert!(gf.ui.flash().contains("2 agents from last time not"));
    });
}

/// gf had no time to note when it saw them last.
#[test]
fn one_killed_with_gf_in_the_middle_of_a_turn_comes_back() {
    with_agents(async |gf| {
        let dir = tempfile::tempdir().expect("dir");
        let file = conversation(dir.path(), "s1.jsonl", Duration::ZERO);
        gf.agent("s1", Some(&file)).await;
        // It wrote on for longer than gf allows one at rest.
        let later = SystemTime::now() + Duration::from_secs(30);
        let written = std::fs::File::options().write(true).open(&file);
        written.expect("file").set_modified(later).expect("time");
        gf.killed_and_started().await;
        assert_eq!(gf.shells(0), [open("s1", true, false)]);
        assert_eq!(gf.not_continued(), 0);
    });
}

#[test]
fn an_agent_comes_back_with_its_role() {
    with_agents(async |gf| {
        let assigned = Assigned {
            given: Some(TakenBy::SystemPromptFile),
            ..Assigned::written("Review only.")
        };
        gf.ui.app.tabs[0]
            .terminal
            .give_role(terminal::Role::new("claude", assigned, false, None));
        gf.agent("s1", None).await;
        gf.quit_and_started().await;
        let shell = gf.ui.app.tabs[0].terminal.id().expect("a shell");
        gf.until_it_runs(0, shell).await;
        gf.hook(shell, "SessionStart", "s1", None).await;
        let role = gf.ui.app.tabs[0].terminal.role_of(shell, "claude", "s1");
        assert_eq!(role.expect("its role").instructions, "Review only.");
    });
}

#[test]
fn quitting_says_that_the_conversations_go_on() {
    with_agents(async |gf| {
        gf.agent("s1", None).await;
        let _ = gf.ui.send(Message::QuitRequested).await;
        assert!(gf.ui.app.quit_asked());
        assert!(
            gf.ui
                .shows("The agents' conversations go on when gf starts again.")
        );
    });
}
