//! Two agents in two shells write to each other. A shell runs `cat` in the
//! agent's place: it shows what gf types.

use std::time::{Duration, Instant};

use gf_agent::call::{Call, Caller, Replier, Reply, Tool};
use gf_agent::install::HookState;
use gf_agent::register::ServerState;
use iced_term::BackendCommand;
use iced_term::Event::BackendCall;

use super::ui_sweep::Ui;
use super::*;
use crate::features::settings_view::{AgentRow, Probe};

pub(super) fn row(key: &str) -> AgentRow {
    AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        additional_hook_file: None,
        messages: Probe::Known(ServerState::Registered("gf-agent-mcp".into())),
    }
}

/// The shell that `shortcut` opens.
async fn open_shell(ui: &mut Ui, shortcut: Shortcut) -> u64 {
    let _ = ui.send(Message::Key(shortcut)).await;
    let terminal = &ui.app.tabs[0].terminal;
    let shell = terminal.id().expect("a shell");
    terminal.drain(shell);
    shell
}

/// gf with Claude in one shell and Codex in the next, both at their prompt.
struct Two {
    ui: Ui,
    claude: u64,
    codex: u64,
}

impl Two {
    async fn open() -> Self {
        let mut ui = Ui::open().await;
        ui.app.settings_page.agents = vec![row("claude"), row("codex")];
        let claude = open_shell(&mut ui, Shortcut::ToggleTerminal).await;
        let codex = open_shell(&mut ui, Shortcut::NewTerminal).await;
        let mut two = Self { ui, claude, codex };
        for (shell, key, session) in [(claude, "claude", "c"), (codex, "codex", "x")] {
            two.type_into(shell, b"cat\r").await;
            two.until("cat runs", |two| two.runs_cat(shell));
            let shells = &mut two.ui.app.tabs[0].terminal;
            shells.show_session(shell, key, session);
        }
        // Any message: gf looks up which repository they are in.
        two.look().await;
        two
    }

    fn runs_cat(&self, shell: u64) -> bool {
        let session = self.ui.app.tabs[0].terminal.session(shell);
        matches!(
            session.expect("shell").current_job(),
            terminal::Job::Running(Some(program)) if program == "cat"
        )
    }

    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(10), "waiting: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    async fn type_into(&mut self, shell: u64, keys: &[u8]) {
        let write = BackendCommand::Write(keys.to_vec());
        let _ = self
            .ui
            .send(Message::Terminal(BackendCall(shell, write)))
            .await;
    }

    fn screen(&self, shell: u64) -> String {
        let mut tabs = self.ui.app.tabs.iter();
        let tab = tabs.find(|tab| tab.terminal.owns(shell));
        let text = tab.expect("its tab").terminal.screen_text(shell);
        // It wraps at the shell's width.
        text.split_whitespace().collect()
    }

    /// How often the screen of `shell` shows a message: once as it is typed,
    /// and once more from `cat` when Return followed.
    fn messages(&self, shell: u64) -> usize {
        self.screen(shell).matches("<gf-messagefrom=").count()
    }

    /// How many messages wait for the agent in `shell`.
    fn waiting(&self, shell: u64) -> Option<usize> {
        let mut cards = self.ui.app.agent_cards.iter();
        let id = agent_messages::card_id(cards.find(|c| c.shell == shell)?);
        Some(self.ui.app.messages.waiting(&id))
    }

    /// What the timer sends while a message waits.
    async fn look(&mut self) {
        let look = agent_messages::Message::Look;
        let _ = self.ui.send(Message::AgentMail(look)).await;
    }

    /// What gf answers to `tool` from the agent of `key`.
    async fn ask(&mut self, key: &str, tool: Tool) -> Reply {
        let codex = key == "codex";
        let call = Call {
            caller: Caller {
                provider: key.into(),
                terminal: (!codex).then(|| self.claude.to_string()),
                session: codex.then(|| "x".into()),
                call: Some("call".into()),
                subagent: false,
            },
            tool,
        };
        self.put(call).await
    }

    async fn put(&mut self, call: Call) -> Reply {
        let (replier, reply) = Replier::new();
        let _ = self.ui.send(Message::AgentCall(call, replier)).await;
        reply.await.expect("a reply")
    }

    async fn write(&mut self, key: &str, to: &str, text: &str) -> Reply {
        let tool = Tool::SendMessage {
            to: to.into(),
            text: text.into(),
            reply_to: None,
        };
        self.ask(key, tool).await
    }

    async fn hook(&mut self, key: &str, event: &str, more: &str) {
        let session = if key == "codex" { "x" } else { "c" };
        let payload = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"{more}}}"#);
        let _ = self
            .ui
            .send(Message::Agent(gf_agent::transport::Envelope {
                provider: key.into(),
                terminal: (key != "codex").then(|| self.claude.to_string()),
                sent: None,
                payload: payload.into_bytes(),
            }))
            .await;
    }

    async fn choose(&mut self, entry: &str) {
        let _ = self
            .ui
            .send(Message::AgentMail(agent_messages::Message::Menu))
            .await;
        assert!(self.ui.app.menu.is_some(), "the menu is open");
        let _ = self.ui.click(entry).await;
    }
}

/// Shells block on their own runtime: not inside a tokio test.
fn with_two(test: impl AsyncFnOnce(Two)) {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async { test(Two::open().await).await });
}

fn done(reply: Reply) -> String {
    match reply {
        Reply::Done(text) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_message_reaches_the_other_agent_and_its_answer_comes_back() {
    with_two(async |mut two| {
        let list = done(two.ask("claude", Tool::ListAgents).await);
        assert!(list.contains(r#""you":"claude@"#), "{list}");
        assert!(list.contains(r#""address":"codex@main""#), "{list}");

        let sent = done(
            two.write("claude", "codex@main", "Are the tests green?")
                .await,
        );
        assert!(sent.contains("goes to codex@main now"), "{sent}");
        assert!(!two.ui.shows("Claude → Codex"), "the user is not asked");
        let codex = two.codex;
        two.until("the message and its Return", |two| two.messages(codex) == 2);
        let shown = two.screen(codex);
        assert!(shown.contains("Arethetestsgreen?"), "{shown}");
        assert!(shown.contains(r#"from="claude@main""#), "{shown}");

        let prompt = r#","prompt":"<gf-message from=\"claude@main\" number=\"1\"> …""#;
        two.hook("codex", "UserPromptSubmit", prompt).await;
        let sent = done(two.write("codex", "claude@main", "They are.").await);
        assert!(sent.contains("goes to claude@main now"), "{sent}");
        let claude = two.claude;
        two.until("the answer", |two| two.messages(claude) == 2);
        assert!(two.screen(claude).contains("Theyare."));
    });
}

#[test]
fn an_agent_at_work_gets_it_when_its_turn_ends() {
    with_two(async |mut two| {
        let codex = two.codex;
        let prompt = r#","prompt":"fix it""#;
        two.hook("codex", "UserPromptSubmit", prompt).await;
        let sent = done(two.write("claude", "codex@main", "hi").await);
        assert!(sent.contains("as soon as it is free"), "{sent}");
        assert_eq!((two.messages(codex), two.waiting(codex)), (0, Some(1)));
        two.hook("codex", "PermissionRequest", r#","tool_name":"Bash""#)
            .await;
        assert_eq!(two.messages(codex), 0, "Return would allow the tool");
        two.hook("codex", "Stop", "").await;
        two.until("the message", |two| two.messages(codex) == 2);
        assert_eq!(two.waiting(codex), Some(0));
    });
}

#[test]
fn a_message_waits_for_what_the_user_types_and_then_goes_by_itself() {
    with_two(async |mut two| {
        let codex = two.codex;
        two.type_into(codex, b"half a thought").await;
        done(two.write("claude", "codex@main", "hi").await);
        two.look().await;
        assert_eq!((two.messages(codex), two.waiting(codex)), (0, Some(1)));
        two.type_into(codex, b"\r").await;
        two.hook("codex", "UserPromptSubmit", r#","prompt":"half a thought""#)
            .await;
        assert_eq!(two.messages(codex), 0);
        two.hook("codex", "Stop", "").await;
        two.until("the message", |two| two.messages(codex) == 2);
    });
}

/// A shell with an agent that shows an empty prompt, as they all draw it,
/// and then runs `then`.
async fn with_prompt(two: &mut Two, then: &str) -> u64 {
    two.ui.app.settings_page.agents.push(row("copilot"));
    let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
    let run = format!("clear; sh -c '{then}'\r");
    two.type_into(shell, run.as_bytes()).await;
    // The shell's own prompt may look the same.
    two.until("the prompt", |two| {
        two.runs_cat(shell) && two.screen(shell).ends_with('❯')
    });
    let shells = &mut two.ui.app.tabs[0].terminal;
    shells.show_session(shell, "copilot", "p");
    two.look().await;
    shell
}

#[test]
fn text_that_is_deleted_again_holds_nothing_back() {
    with_two(async |mut two| {
        let shell = with_prompt(&mut two, r#"printf "❯ "; exec cat"#).await;
        two.type_into(shell, b"fix").await;
        two.until("the text", |two| two.screen(shell).ends_with("fix"));
        done(two.write("claude", "copilot@main", "hi").await);
        two.look().await;
        assert_eq!((two.messages(shell), two.waiting(shell)), (0, Some(1)));
        two.type_into(shell, b"\x7f\x7f\x7f").await;
        // It may go as soon as the text is gone, or with a later look.
        for _ in 0..100 {
            two.look().await;
            if two.waiting(shell) == Some(0) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        two.until("the message", |two| two.messages(shell) == 2);
    });
}

/// A line that runs `cat` as a program called `name`, at the empty prompt
/// of an agent, and the folder that program is in. Unlike an agent it reads by
/// the line, and a terminal never hands it one of more than 1 KiB: a role or a
/// message typed to it has to be shorter, which gf's sample roles are not.
#[cfg(target_os = "macos")]
pub(super) fn stand_in(name: &str) -> (tempfile::TempDir, String) {
    let bin = tempfile::tempdir().expect("folder");
    let program = bin.path().join(name);
    std::fs::copy("/bin/cat", &program).expect("copy");
    // A copy of the system's needs a signature.
    let signed = std::process::Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&program)
        .output()
        .expect("codesign");
    assert!(signed.status.success(), "{signed:?}");
    let run = format!("clear; sh -c 'printf \"❯ \"; exec {}'", program.display());
    (bin, run)
}

/// Copilot and Codex name their session with their first prompt.
#[cfg(target_os = "macos")]
#[test]
fn an_agent_that_was_just_started_is_there_and_takes_a_message() {
    with_two(async |mut two| {
        two.ui.app.settings_page.agents.push(row("copilot"));
        let (_bin, run) = stand_in("copilot");
        let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
        two.type_into(shell, format!("{run}\r").as_bytes()).await;
        let started = Instant::now();
        let list = loop {
            // As its output does.
            let output = BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup);
            let _ = two
                .ui
                .send(Message::Terminal(BackendCall(shell, output)))
                .await;
            let list = done(two.ask("claude", Tool::ListAgents).await);
            if list.contains("copilot@main") {
                break list;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "{list}");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(list.contains(r#""state":"idle""#), "{list}");
        two.until("its prompt", |two| two.screen(shell).ends_with('❯'));
        // The command that started it is not taken for its prompt.
        std::thread::sleep(Duration::from_millis(2100));
        let sent = done(two.write("claude", "copilot@main", "hi").await);
        assert!(sent.contains("goes to copilot@main now"), "{sent}");
        two.until("the message", |two| two.messages(shell) == 2);

        // Its first event: the same agent, under the same name.
        let hook = |event: &str| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "copilot".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: format!(r#"{{"session_id":"p","hook_event_name":"{event}"}}"#)
                    .into_bytes(),
            })
        };
        let _ = two.ui.send(hook("SessionStart")).await;
        let _ = two.ui.send(hook("UserPromptSubmit")).await;
        let card = two.ui.app.agent_cards.iter().find(|c| c.shell == shell);
        let card = card.expect("a card");
        assert_eq!(card.session.as_deref(), Some("p"));
        assert_eq!(card.address.as_deref(), Some("copilot@main"));
        done(two.write("claude", "copilot@main", "more").await);
        assert_eq!(two.waiting(shell), Some(1), "it is at work");
        let _ = two.ui.send(hook("Stop")).await;
        two.until("the next message", |two| two.messages(shell) == 4);
    });
}

#[test]
fn a_command_the_agent_says_nothing_of_holds_back_only_for_a_moment() {
    with_two(async |mut two| {
        let quiet = r#"stty -echo; printf "❯ "; exec cat >/dev/null"#;
        let shell = with_prompt(&mut two, quiet).await;
        two.type_into(shell, b"/theme\r").await;
        done(two.write("claude", "copilot@main", "hi").await);
        assert_eq!(two.waiting(shell), Some(1), "it may open a list");
        std::thread::sleep(Duration::from_millis(2100));
        two.look().await;
        assert_eq!(two.waiting(shell), Some(0));
    });
}

#[test]
fn a_key_pressed_after_the_message_keeps_gf_from_pressing_return() {
    with_two(async |mut two| {
        let codex = two.codex;
        let shells = &mut two.ui.app.tabs[0].terminal;
        shells.type_message(codex, "~~~~".into());
        two.type_into(codex, b"~").await;
        two.until("the text", |two| two.screen(codex).contains("~~~~~"));
        let submit = agent_messages::Message::Submit(codex);
        let _ = two.ui.send(Message::AgentMail(submit)).await;
        std::thread::sleep(Duration::from_millis(100));
        // `cat` would repeat the line after a Return.
        let shown = two.screen(codex);
        assert_eq!(shown.matches("~~~~~").count(), 1, "no Return: {shown}");
    });
}

#[test]
fn a_message_whose_return_would_answer_a_question_is_sent_later() {
    with_two(async |mut two| {
        let codex = two.codex;
        let text = "<gf-message from=first>";
        let shells = &mut two.ui.app.tabs[0].terminal;
        shells.type_message(codex, text.into());
        two.until("the text", |two| two.messages(codex) == 1);
        two.hook("codex", "PermissionRequest", r#","tool_name":"Bash""#)
            .await;
        let shells = &mut two.ui.app.tabs[0].terminal;
        assert!(shells.submit_message(codex), "still due");
        two.hook("codex", "Stop", "").await;
        // Another one does not get into the first.
        done(two.write("claude", "codex@main", "hi").await);
        assert_eq!((two.messages(codex), two.waiting(codex)), (1, Some(1)));
        let shells = &mut two.ui.app.tabs[0].terminal;
        assert!(shells.submit_message(codex), "sent, and to be looked at");
        assert!(!shells.submit_message(codex), "and only once: it is gone");
        two.until("the Return", |two| two.messages(codex) == 2);
        two.hook("codex", "UserPromptSubmit", "").await;
        two.hook("codex", "Stop", "").await;
        two.until("the other one", |two| two.messages(codex) == 4);
    });
}

#[test]
fn a_message_arrives_though_its_sender_has_gone() {
    with_two(async |mut two| {
        let codex = two.codex;
        two.hook("codex", "UserPromptSubmit", r#","prompt":"fix it""#)
            .await;
        done(
            two.write("claude", "codex@main", "The parser is done.")
                .await,
        );
        two.hook("claude", "SessionEnd", "").await;
        two.hook("codex", "Stop", "").await;
        two.until("the message", |two| two.messages(codex) == 2);
        assert!(two.screen(codex).contains("Theparserisdone."));
    });
}

#[test]
fn a_question_goes_with_the_last_agents() {
    with_two(async |mut two| {
        let prompt = r#","prompt":"fix it""#;
        two.hook("codex", "UserPromptSubmit", prompt).await;
        for _ in 0..=gf_agent::mail::LIMIT {
            done(two.write("claude", "codex@main", "hi").await);
        }
        assert!(two.ui.shows("Claude → Codex"));
        for shell in [two.claude, two.codex] {
            two.ui.app.tabs[0].terminal.close(shell);
        }
        let _ = two.ui.send(Message::AgentQuiet).await;
        assert!(!two.ui.shows("Claude → Codex"));
    });
}

#[test]
fn a_dialog_between_turns_is_not_answered_with_a_message() {
    with_two(async |mut two| {
        two.ui.app.settings_page.agents.push(row("antigravity"));
        let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
        let gate = tempfile::tempdir().expect("folder");
        let signed_in = gate.path().join("signed-in");
        // It asks the user to sign in, until they have.
        let run = format!(
            "sh -c 'printf \"\\033]7501;state=blocked:kind=auth\\007asks\\n\"; \
             until [ -e {} ]; do sleep 0.05; done; \
             printf \"\\033]7501;state=idle\\007rests\\n\"; exec cat'\r",
            signed_in.display()
        );
        two.type_into(shell, run.as_bytes()).await;
        two.until("the dialog", |two| {
            two.screen(shell).contains("asks'") || two.screen(shell).ends_with("asks")
        });
        let shells = &mut two.ui.app.tabs[0].terminal;
        shells.show_session(shell, "antigravity", "g");
        done(two.write("claude", "antigravity@main", "hi").await);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(two.messages(shell), 0, "{}", two.screen(shell));

        std::fs::write(&signed_in, "").expect("sign in");
        two.until("its prompt", |two| two.screen(shell).ends_with("rests"));
        let _ = two.ui.send(Message::AgentQuiet).await;
        two.until("the message", |two| two.messages(shell) == 2);
    });
}

#[test]
fn a_long_exchange_waits_for_the_user_who_can_stop_it() {
    with_two(async |mut two| {
        let prompt = r#","prompt":"fix it""#;
        two.hook("codex", "UserPromptSubmit", prompt).await;
        for _ in 0..gf_agent::mail::LIMIT {
            let sent = done(two.write("claude", "codex@main", "hi").await);
            assert!(sent.contains("goes to codex@main"), "{sent}");
        }
        let sent = done(two.write("claude", "codex@main", "hi").await);
        assert!(sent.contains("asks the user"), "{sent}");
        // Nothing else tells it so.
        assert!(sent.contains("means that they agreed"), "{sent}");
        assert!(two.ui.shows("Claude → Codex"));
        two.choose("let them go on").await;
        assert!(!two.ui.shows("Claude → Codex"));

        for _ in 1..gf_agent::mail::LIMIT {
            done(two.write("claude", "codex@main", "hi").await);
        }
        let sent = done(two.write("claude", "codex@main", "hi").await);
        assert!(sent.contains("asks the user"), "{sent}");
        two.choose("stop them").await;
        let again = two.write("claude", "codex@main", "hi").await;
        assert!(matches!(&again, Reply::Refused(why) if why.contains("stopped")));
        two.hook("claude", "UserPromptSubmit", r#","prompt":"ask Codex""#)
            .await;
        let sent = done(two.write("claude", "codex@main", "hi").await);
        assert!(sent.contains("goes to codex@main"), "{sent}");
    });
}

/// Claude Code marks what gf pastes, and hands it to its hook like that.
#[test]
fn what_claude_gets_from_an_agent_does_not_start_the_count_anew() {
    with_two(async |mut two| {
        let prompt = r#","prompt":"\n\n<pasted_content id=\"88b0\">\n<gf-message from=\"codex@main\" number=\"1\">\nhi\n</gf-message>\n</pasted_content id=\"88b0\">\n""#;
        for _ in 0..gf_agent::mail::LIMIT {
            let sent = done(two.write("codex", "claude@main", "hi").await);
            assert!(sent.contains("goes to claude@main"), "{sent}");
            two.hook("claude", "UserPromptSubmit", prompt).await;
        }
        let sent = done(two.write("codex", "claude@main", "hi").await);
        assert!(sent.contains("asks the user"), "{sent}");
        two.choose("stop them").await;
        two.hook("claude", "UserPromptSubmit", prompt).await;
        let again = two.write("codex", "claude@main", "hi").await;
        assert!(matches!(&again, Reply::Refused(why) if why.contains("stopped")));
    });
}

#[test]
fn an_agent_in_another_repository_inside_the_tree_is_not_reached() {
    with_two(async |mut two| {
        let root = two.ui.app.tabs[0].repo.cwd().to_owned();
        let (inner, folder) = (root.join("vendor/other"), root.join("src"));
        std::fs::create_dir_all(inner.join(".git")).expect("folder");
        std::fs::write(inner.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        std::fs::create_dir_all(&folder).expect("folder");
        let moves = |to: &Path| {
            let to = serde_json::to_string(to).expect("a path");
            format!(r#","prompt":"go on","cwd":{to}"#)
        };
        // In its own repository, what waits for it stays as it moves.
        two.hook("codex", "UserPromptSubmit", r#","prompt":"go""#)
            .await;
        done(two.write("claude", "codex@main", "hi").await);
        two.hook("codex", "UserPromptSubmit", &moves(&folder)).await;
        let codex = two.codex;
        assert_eq!(two.waiting(codex), Some(1));
        let list = done(two.ask("claude", Tool::ListAgents).await);
        assert!(list.contains("codex@main"), "{list}");

        two.hook("codex", "UserPromptSubmit", &moves(&inner)).await;
        let list = done(two.ask("claude", Tool::ListAgents).await);
        assert!(!list.contains("codex@"), "{list}");
        let refused = two.write("claude", "codex@main", "hi").await;
        assert!(matches!(refused, Reply::Refused(_)), "{refused:?}");
        let mut cards = two.ui.app.agent_cards.iter();
        let card = cards.find(|c| c.shell == codex).expect("a card");
        assert!(card.unnamed().contains("another repository"));
    });
}

#[test]
fn only_a_known_main_agent_is_answered() {
    with_two(async |mut two| {
        let call =
            |provider: &str, terminal: Option<&str>, session: Option<&str>, call: &str| Call {
                caller: Caller {
                    provider: provider.into(),
                    terminal: terminal.map(Into::into),
                    session: session.map(Into::into),
                    call: Some(call.into()),
                    subagent: false,
                },
                tool: Tool::ListAgents,
            };
        let shell = two.claude.to_string();
        // Codex cannot be told by the shell its server was started from.
        for stranger in [
            call("codex", Some(&shell), None, "1"),
            call("codex", None, Some("other"), "1"),
            call("claude", Some("999999"), None, "1"),
            call("copilot", Some(&shell), None, "1"),
        ] {
            assert_eq!(two.put(stranger).await, Reply::NotHere);
        }
        let tool = r#","agent_id":"a1","agent_type":"x","tool_name":"mcp__gf__list_agents","tool_use_id":"sub""#;
        two.hook("claude", "PreToolUse", tool).await;
        let by_subagent = two.put(call("claude", Some(&shell), None, "sub")).await;
        assert!(matches!(by_subagent, Reply::Refused(_)));
        let by_main = two.put(call("claude", Some(&shell), None, "main")).await;
        assert!(matches!(by_main, Reply::Done(_)));
    });
}

#[test]
fn an_agent_without_gfs_tools_is_not_offered() {
    with_two(async |mut two| {
        two.ui.app.settings_page.agents[1].messages = Probe::Known(ServerState::Absent);
        let list = done(two.ask("claude", Tool::ListAgents).await);
        assert!(!list.contains("codex@"), "{list}");
    });
}

#[tokio::test]
async fn enabling_an_agent_enables_its_messages_too() {
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    for name in ["gf-agent-hook", "gf-agent-mcp"] {
        std::fs::write(home.path().join(name), name).expect("shipped");
    }
    ui.app.agent_home = agents::Home::at(home.path(), Some(home.path().join("gf-agent-hook")));
    let codex = home.path().join(".codex");
    let config = codex.join("config.toml");
    std::fs::create_dir_all(&codex).expect("folder");
    std::fs::write(&config, "model = \"m\"\n").expect("config");
    let read = || {
        let files = std::fs::read_dir(&codex).expect("folder");
        files
            .map(|file| file.expect("file").path())
            .filter(|path| !path.to_string_lossy().contains("gf-backup"))
            .map(|path| std::fs::read_to_string(path).expect("text"))
            .collect::<String>()
    };
    let set = |on| Message::Settings(settings_view::Message::AgentHook("codex", on));
    let section = || {
        let agents = settings_view::Section::Agents;
        Message::Settings(settings_view::Message::Section(agents))
    };
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.send(section()).await;

    // Not to be asked about hooks was no yes to messages.
    ui.app.settings.confirm.skip("agent-hook");
    let _ = ui.send(set(true)).await;
    assert_eq!(read(), "model = \"m\"\n", "asked first");
    assert!(ui.shows("message and start other agents without asking you"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let placed = ui.app.paths.data_dir().join("bin").join("gf-agent-mcp");
    assert!(placed.is_file());
    assert!(read().contains("[mcp_servers.gf]"), "{}", read());
    assert!(read().contains("gf-agent-hook"), "{}", read());
    assert!(ui.app.settings_page.exchanges_messages("codex"));

    // Set up by an older gf: the hook, without the server.
    let hook = |ui: &Ui| {
        let row = ui.app.settings_page.agents.iter();
        let row = row.clone().find(|r| r.provider.key == "codex");
        row.expect("a row").hook.clone()
    };
    let before = hook(&ui);
    let with = std::fs::read_to_string(&config).expect("config");
    let (without, _) = with.split_once("[mcp_servers.gf]").expect("server");
    std::fs::write(&config, without).expect("config");
    // Settings reads them as it opens.
    let _ = ui
        .send(Message::Settings(settings_view::Message::Close))
        .await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.send(section()).await;
    for row in &mut ui.app.settings_page.agents {
        row.found = true;
    }
    assert!(ui.shows("no messages yet"));
    ui.click("Update").await;
    assert!(!ui.shows("hook of an older gf"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.settings_page.exchanges_messages("codex"));
    assert_eq!(hook(&ui), before, "the hook is left as it was");

    let _ = ui.send(set(false)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!read().contains("mcp_servers"), "{}", read());
    assert!(!read().contains("gf-agent-hook"), "{}", read());
}

#[tokio::test]
async fn settings_offer_to_allow_the_tools_that_are_not() {
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    for name in ["gf-agent-hook", "gf-agent-mcp"] {
        std::fs::write(home.path().join(name), name).expect("shipped");
    }
    ui.app.agent_home = agents::Home::at(home.path(), Some(home.path().join("gf-agent-hook")));
    let settings = home.path().join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(settings.parent().expect("folder")).expect("folder");
    std::fs::write(&settings, "{ // a comment\n}").expect("settings");
    let set = Message::Settings(settings_view::Message::AgentHook("antigravity", true));
    let agents = settings_view::Section::Agents;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(agents)))
        .await;
    let _ = ui.send(set).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    for row in &mut ui.app.settings_page.agents {
        row.found = true;
    }
    assert!(ui.shows("do not allow gf's tools"));

    std::fs::write(&settings, "{\"model\": \"m\"}").expect("settings");
    ui.click("Allow").await;
    assert!(ui.shows("Adds what gf is missing"), "the hook is there");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let text = std::fs::read_to_string(&settings).expect("settings");
    assert!(
        text.contains("mcp(gf/*)") && text.contains("model"),
        "{text}"
    );
    assert!(!ui.shows("do not allow gf's tools"));
}

#[test]
fn antigravity_writes_too_but_only_from_the_session_in_its_shell() {
    with_two(async |mut two| {
        two.ui.app.settings_page.agents.push(row("antigravity"));
        let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
        let shells = &mut two.ui.app.tabs[0].terminal;
        shells.show_session(shell, "antigravity", "g");
        let mode = worktrees::RefsMode::Worktrees;
        let _ = two.ui.send(Message::RefsMode(mode)).await;
        let _ = two.ui.send(Message::AgentQuiet).await;
        assert!(two.ui.shows("Agy"), "a row of its card");

        let from = |session: &str, subagent, tool| Call {
            caller: Caller {
                provider: "antigravity".into(),
                terminal: Some(shell.to_string()),
                session: Some(session.into()),
                call: None,
                subagent,
            },
            tool,
        };
        let send = || Tool::SendMessage {
            to: "claude@main".into(),
            text: "The parser is done.".into(),
            reply_to: None,
        };
        // Of its shared server, started in this shell.
        assert_eq!(
            two.put(from("elsewhere", false, send())).await,
            Reply::NotHere
        );
        let refused = two.put(from("g", true, send())).await;
        assert!(matches!(refused, Reply::Refused(_)), "{refused:?}");
        done(two.put(from("g", false, send())).await);
        let claude = two.claude;
        two.until("its message", |two| two.messages(claude) == 2);
        let read = two.screen(claude);
        assert!(read.contains("antigravity@main") && read.contains("Theparserisdone."));

        done(two.write("claude", "antigravity@main", "Thanks!").await);
        assert_eq!(two.waiting(shell), Some(1), "nothing runs in that shell");
    });
}

/// Where a press of `button` sends what `wanted` tells, among the texts shown.
fn sending(
    ui: &Ui,
    button: iced::mouse::Button,
    wanted: impl Fn(&worktrees::Message) -> bool,
) -> Vec<super::ui_sweep::Target> {
    let mut found = ui.targets();
    found.retain(|t| {
        let sent = ui.press(t.at, button);
        sent.iter()
            .any(|m| matches!(m, Message::Worktrees(m) if wanted(m)))
    });
    found
}

#[test]
fn a_card_leads_to_each_of_its_agents_and_copies_their_names() {
    use iced::mouse::Button::{Left, Right};
    use worktrees::Message as Cards;
    with_two(async |mut two| {
        let mode = worktrees::RefsMode::Worktrees;
        let _ = two.ui.send(Message::RefsMode(mode)).await;
        let _ = two.ui.send(Message::AgentQuiet).await;
        two.ui.settle();
        let (claude, codex) = (two.claude, two.codex);
        let shown = |two: &Two| two.ui.app.tabs[0].terminal.id();
        assert_eq!(shown(&two), Some(codex));

        // A click anywhere on an agent goes to its shell.
        let rows = sending(
            &two.ui,
            Left,
            |m| matches!(m, Cards::Agent(id) if *id == claude),
        );
        let title = rows.iter().find(|t| t.label.trim() == "Claude");
        let title = title.expect("its row").clone();
        let _ = two.ui.click_at(&title, Left).await;
        assert_eq!(shown(&two), Some(claude));

        // At the row's end the pointer finds the button that copies its
        // name, and copying goes nowhere.
        let copies = |m: &Cards| matches!(m, Cards::CopyName(_, id) if *id == codex);
        let copy = sending(&two.ui, Left, copies);
        let copy = copy.first().expect("a button over its age").clone();
        let _ = two.ui.click_at(&copy, Left).await;
        assert_eq!(two.ui.flash(), "copied codex@main");
        assert_eq!(shown(&two), Some(claude), "the shell stays");

        let _ = two.ui.click_at(&title, Right).await;
        let menu = two.ui.app.menu.as_ref().expect("its own menu");
        assert_eq!(menu.title(), "Claude · main");
        let _ = two.ui.click("copy name").await;
        assert_eq!(two.ui.flash(), "copied claude@main");
    });
}

/// Draws the question and the settings.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_agent_messages`.
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_agent_messages() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in ["dark", "studio-light"] {
        with_two(async |mut two| {
            two.ui.app.set_theme(theme);
            let mode = worktrees::RefsMode::Worktrees;
            let _ = two.ui.send(Message::RefsMode(mode)).await;
            let text = "The rounding in totals.rs changed: does the invoice view still match?";
            two.type_into(two.codex, b"half a thought").await;
            for _ in 0..=gf_agent::mail::LIMIT {
                done(two.write("claude", "codex@main", text).await);
            }
            two.ui.settle();
            let menu = Message::AgentMail(agent_messages::Message::Menu);
            let _ = two.ui.send(menu).await;
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-question"));
            two.ui.app.menu = None;
            let _ = two.ui.send(Message::Key(Shortcut::Settings)).await;
            two.ui.app.settings_page.agents = vec![row("claude"), row("codex")];
            two.ui.app.settings_page.agents[1].messages = Probe::Known(ServerState::Absent);
            two.ui.app.settings_page.section = settings_view::Section::Agents;
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-settings"));
        });
    }
}

/// Draws the agents of a card: at rest, picked, with the pointer on one, and
/// unfolded.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_agent_tree`.
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_agent_tree() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in ["studio-dark", "studio-light", "modern-dark", "dark"] {
        with_two(async |mut two| {
            two.ui.app.set_theme(theme);
            let root = tempfile::tempdir().expect("trees");
            let base = root.path().canonicalize().expect("real path");
            for name in ["feat/checkout", "feat/dark-mode", "fix/typo"] {
                let at = base.join(name.replace('/', "-"));
                let at = at.to_str().expect("path").to_owned();
                let add = ["worktree", "add", "-q", "-b", name, &at, "main"];
                two.ui.fixture.repo.git(&add);
            }
            std::fs::write(base.join("feat-dark-mode/theme.rs"), "// x\n").expect("write");
            let _ = two.ui.send(Message::Key(Shortcut::Refresh)).await;
            let mode = worktrees::RefsMode::Worktrees;
            let _ = two.ui.send(Message::RefsMode(mode)).await;
            let agents = [
                (
                    "claude",
                    "feat-checkout",
                    "Checkout and pricing review",
                    "PermissionRequest",
                    "npm test",
                ),
                (
                    "codex",
                    "feat-checkout",
                    "Write regression tests",
                    "PreToolUse",
                    "cargo test totals",
                ),
                (
                    "claude",
                    "feat-dark-mode",
                    "다크 모드 색 토큰 정리",
                    "PreToolUse",
                    "rg '#[0-9a-f]{6}' src",
                ),
                (
                    "claude",
                    "feat-dark-mode",
                    "Contrast check",
                    "PreToolUse",
                    "npm run contrast",
                ),
                (
                    "antigravity",
                    "feat-dark-mode",
                    "Screenshots",
                    "PreToolUse",
                    "ls",
                ),
                (
                    "claude",
                    "feat-dark-mode",
                    "Release notes",
                    "PermissionRequest",
                    "git push",
                ),
                // On the main tree's card, subagents are only counted.
                ("claude", "main", "Main review", "PreToolUse", "ls"),
            ];
            let main = two
                .ui
                .fixture
                .repo
                .path()
                .canonicalize()
                .expect("real path");
            let tree = |name: &str| match name {
                "main" => main.clone(),
                name => base.join(name),
            };
            for (n, (key, place, task, event, command)) in agents.into_iter().enumerate() {
                let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
                let shells = &mut two.ui.app.tabs[0].terminal;
                shells.show_session(shell, key, &format!("shot{n}"));
                let mut events = vec![
                    serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": task}),
                    serde_json::json!({
                        "hook_event_name": event,
                        "tool_name": "Bash",
                        "tool_input": {"command": command},
                    }),
                ];
                // Subagent lines: more than fit, and one whose turn is over.
                let sub = |id: usize, kind: &str, event: &str| {
                    serde_json::json!({
                        "hook_event_name": event,
                        "agent_id": format!("sub{id}"),
                        "agent_type": kind,
                        "tool_name": "Bash",
                        "tool_input": {"command": "rg 'a long pattern that is cut' src/checkout"},
                    })
                };
                if n == 1 {
                    let kinds = ["Review pricing rules", "Explore", "general-purpose"];
                    for (id, kind) in kinds.into_iter().chain(["Explore", "Plan"]).enumerate() {
                        events.push(sub(id, kind, "SubagentStart"));
                    }
                    for id in [1, 3, 4] {
                        events.push(sub(id, "Explore", "SubagentStop"));
                    }
                    events.push(sub(2, "general-purpose", "PreToolUse"));
                }
                if n == 6 {
                    events.push(sub(0, "Explore", "SubagentStart"));
                    events.push(sub(1, "Plan", "SubagentStart"));
                    events.push(sub(1, "Plan", "SubagentStop"));
                }
                if n == 2 {
                    events.push(sub(0, "Explore", "SubagentStart"));
                    events.push(serde_json::json!({"hook_event_name": "Stop"}));
                }
                for raw in events {
                    let mut raw = raw;
                    raw["session_id"] = format!("shot{n}").into();
                    raw["cwd"] = tree(place).to_str().expect("path").into();
                    let hook = Message::Agent(gf_agent::transport::Envelope {
                        provider: key.into(),
                        terminal: Some(shell.to_string()),
                        sent: None,
                        payload: raw.to_string().into_bytes(),
                    });
                    let _ = two.ui.send(hook).await;
                }
            }
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-tree"));
            let with_subagents = two.ui.app.tabs[0]
                .worktrees
                .agent_shells(&tree("feat-checkout"))[1];
            let pick = worktrees::Message::Pick(
                tree("feat-checkout"),
                worktrees::Spot::Agent(with_subagents),
            );
            let _ = two.ui.send(Message::Worktrees(pick)).await;
            two.ui.settle();
            two.ui
                .shoot(&dir, &format!("{theme}-tree-subagents-picked"));
            let nth = |two: &Two, n: usize| {
                two.ui.app.tabs[0]
                    .worktrees
                    .agent_shells(&tree("feat-dark-mode"))[n]
            };
            let card = |m| Message::Worktrees(m);
            let second = nth(&two, 1);
            let pick =
                worktrees::Message::Pick(tree("feat-dark-mode"), worktrees::Spot::Agent(second));
            let _ = two.ui.send(card(pick)).await;
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-tree-picked"));
            let row = sending(
                &two.ui,
                iced::mouse::Button::Left,
                |m| matches!(m, worktrees::Message::Agent(id) if *id == second),
            );
            super::ui_sweep::shoot_hover(&two.ui, row[0].at, &dir, &format!("{theme}-tree-hover"));
            let unfold = worktrees::Message::Unfold(tree("feat-dark-mode"));
            let _ = two.ui.send(card(unfold)).await;
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-tree-unfolded"));
            let unfold = worktrees::Message::Unfold(
                two.ui.app.tabs[0].worktrees.cards()[0].tree.path.clone(),
            );
            let _ = two.ui.send(card(unfold)).await;
            two.ui.settle();
            two.ui.shoot(&dir, &format!("{theme}-tree-main-unfolded"));
        });
    }
}

/// Agents that agents start. Copilot stands in for all of them: its hooks
/// name the shell they run in.
#[cfg(target_os = "macos")]
mod starts {
    use super::*;

    fn start(branch: &str, agent: &str) -> Tool {
        Tool::StartAgent {
            branch: branch.into(),
            agent: agent.into(),
            task: "Fix the totals".into(),
            from: None,
            role: None,
        }
    }

    impl Two {
        /// Lets agents start a Copilot that runs `cat`.
        fn with_copilot(&mut self) -> tempfile::TempDir {
            self.ui.app.settings_page.agents.push(row("copilot"));
            let (bin, run) = stand_in("copilot");
            self.ui.app.agent_starts.stand_in = Some(run);
            bin
        }

        /// What the agent in `shell`, started by one, asks gf.
        async fn copilot_asks(&mut self, shell: u64, tool: Tool) -> Reply {
            let caller = Caller {
                provider: "copilot".into(),
                terminal: Some(shell.to_string()),
                session: None,
                call: Some("c".into()),
                subagent: false,
            };
            self.put(Call { caller, tool }).await
        }

        /// Claude starts a Copilot, which takes its task; its shell.
        async fn started_at_work(&mut self) -> u64 {
            done(self.ask("claude", start("fix/a", "copilot")).await);
            let shell = self.started("fix-a");
            self.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            self.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"<gf-message>""#)
                .await;
            shell
        }

        /// The Copilot in `shell` writes to Codex, then ends its turn.
        async fn copilot_writes_and_ends(&mut self, shell: u64, reply_to: Option<u64>) {
            let tool = Tool::SendMessage {
                to: "codex@main".into(),
                text: "20 percent.".into(),
                reply_to,
            };
            done(self.copilot_asks(shell, tool).await);
            self.copilot_hook(shell, "Stop", r#","last_assistant_message":"Done.""#)
                .await;
        }

        /// Claude reads what it got: the next message can come.
        async fn claude_reads(&mut self) {
            self.hook("claude", "UserPromptSubmit", "").await;
            self.hook("claude", "Stop", "").await;
        }

        fn messages_end(&self, shell: u64) -> usize {
            self.screen(shell).matches("</gf-message>").count()
        }

        /// The shell of the agent started in the tree of `branch`.
        fn started(&self, folder: &str) -> u64 {
            let mut tabs = self.ui.app.tabs.iter();
            let tab = tabs.find(|tab| tab.repo.cwd().ends_with(folder));
            let shell = tab.expect("a tab").terminal.id().expect("a shell");
            let drained = self.ui.app.tabs.iter().find(|t| t.terminal.owns(shell));
            drained.expect("its tab").terminal.drain(shell);
            shell
        }

        /// Until `done`, with the wakeups that the output of `shell` causes.
        async fn wake_until(&mut self, shell: u64, what: &str, done: impl Fn(&Self) -> bool) {
            let start = Instant::now();
            while !done(self) {
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "waiting: {what}\n{}",
                    self.screen(shell)
                );
                let output =
                    BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup);
                let wake = Message::Terminal(BackendCall(shell, output));
                let _ = self.ui.send(wake).await;
                std::thread::sleep(Duration::from_millis(30));
            }
        }

        async fn copilot_hook(&mut self, shell: u64, event: &str, more: &str) {
            let payload = format!(r#"{{"session_id":"w","hook_event_name":"{event}"{more}}}"#);
            let envelope = gf_agent::transport::Envelope {
                provider: "copilot".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: payload.into_bytes(),
            };
            let _ = self.ui.send(Message::Agent(envelope)).await;
        }
    }

    fn start_as(branch: &str, agent: &str, role: &str) -> Tool {
        match start(branch, agent) {
            Tool::StartAgent {
                branch,
                agent,
                task,
                from,
                ..
            } => Tool::StartAgent {
                branch,
                agent,
                task,
                from,
                role: Some(role.into()),
            },
            tool => tool,
        }
    }

    #[test]
    fn a_leader_starts_an_agent_with_a_role_it_names() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let list = done(two.ask("claude", Tool::ListAgents).await);
            assert!(list.contains(r#""roles":[{"name":"Reviewer""#), "{list}");

            let unknown = two
                .ask("claude", start_as("fix/a", "copilot", "poet"))
                .await;
            let Reply::Refused(why) = unknown else {
                panic!("{unknown:?}");
            };
            let roles: Vec<_> = two.ui.app.roles().iter().map(|r| r.name.clone()).collect();
            assert!(why.contains(&roles.join(", ")), "{why}");
            assert_eq!(two.ui.app.tabs.len(), 1, "no worktree for it");

            done(
                two.ask("claude", start_as("fix/a", "copilot", "reviewer"))
                    .await,
            );
            let flash = two.ui.flash();
            assert!(flash.contains("Copilot as Reviewer in fix/a"), "{flash}");
            let shell = two.started("fix-a");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            // Copilot reads it from a folder of gf's.
            let folders = std::fs::read_dir(two.ui.app.paths.data_dir().join("roles"));
            let file = folders
                .expect("roles")
                .flatten()
                .map(|f| {
                    f.path()
                        .join(".github/instructions/gf-role.instructions.md")
                })
                .find(|file| file.is_file());
            let file = std::fs::read_to_string(file.expect("the file")).expect("read");
            assert!(file.contains("Review"), "{file}");
            assert!(!two.screen(shell).contains("startedyouwiththerole"));

            let prompt = r#","prompt":"<gf-message>","cwd":"/a""#;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            let mut cards = two.ui.app.agent_cards.iter();
            let card = cards.find(|c| c.shell == shell).expect("a card");
            assert_eq!(card.role.as_deref(), Some("Reviewer"));
            assert_eq!(card.started_by.as_deref(), Some("claude@main"));
            let record = two.ui.app.agent_session("copilot", "w").expect("kept");
            assert_eq!(
                record.role.as_ref().and_then(|r| r.id.as_deref()),
                Some("builtin-reviewer")
            );
        });
    }

    #[test]
    fn a_role_no_file_can_give_goes_with_the_task() {
        with_two(async |mut two| {
            two.ui.app.settings_page.agents.push(row("antigravity"));
            let (_bin, run) = stand_in("agy");
            two.ui.app.agent_starts.stand_in = Some(run);
            two.ui.app.save_role(None, "Docs", "Write the docs.");
            done(
                two.ask("claude", start_as("fix/a", "antigravity", "Docs"))
                    .await,
            );
            let shell = two.started("fix-a");
            // One prompt: the role, then the work.
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            let text = two.screen(shell);
            let role = text.find("startedyouwiththeroleDocs").expect("the role");
            let task = text.find("Fixthetotals").expect("the task");
            assert!(role < task, "{text}");
            assert_eq!(text.matches("</gf-message>").count(), 2, "{text}");
        });
    }

    #[test]
    fn an_agent_gets_a_worktree_a_task_and_hands_back_its_answer() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let root = two.ui.app.tabs[0].repo.cwd().to_owned();
            std::fs::write(root.join(".worktreeinclude"), ".env\n").expect("write");
            std::fs::write(root.join(".git/info/exclude"), ".env\n").expect("write");
            std::fs::write(root.join(".env"), "KEY=1\n").expect("write");
            let shown = two.ui.app.tabs[0].terminal.id();

            let list = done(two.ask("claude", Tool::ListAgents).await);
            assert!(
                list.contains(r#""can_start":["claude","codex","copilot"]"#),
                "{list}"
            );
            assert!(
                list.contains(r#""branches_with_a_worktree":["main""#),
                "{list}"
            );
            let reply = done(two.ask("claude", start("fix/totals", "Copilot")).await);
            assert!(reply.contains("a new worktree of fix/totals"), "{reply}");
            assert!(
                two.ui.flash().contains("in fix/totals"),
                "{}",
                two.ui.flash()
            );

            // Behind what the user looks at.
            let app = &two.ui.app;
            assert_eq!((app.tabs.len(), app.active), (2, 0));
            assert_eq!(app.tabs[0].terminal.id(), shown);
            let tree = app.tabs[1].repo.cwd().to_owned();
            assert!(tree.ends_with("fix-totals"), "{}", tree.display());
            assert!(tree.join(".env").is_file(), "copied before the agent runs");

            let shell = two.started("fix-totals");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            let text = two.screen(shell);
            assert!(text.contains(r#"from="claude@main""#), "{text}");
            assert!(text.contains("Fixthetotals"), "{text}");
            let mut cards = two.ui.app.agent_cards.iter();
            let card = cards.find(|c| c.shell == shell).expect("a card");
            assert_eq!(card.started_by.as_deref(), Some("claude@main"));
            assert_eq!(card.address.as_deref(), Some("copilot@fix/totals"));

            let prompt = r#","prompt":"<gf-message from=\"claude@main\" number=\"1\">""#;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            // Copilot's hook names the log its answer is in.
            let log = root.join(".git/events.jsonl");
            let lines = [
                r#"{"type":"user.message","data":{}}"#,
                r#"{"type":"assistant.message","data":{"content":"Two tests cover it."}}"#,
                r#"{"type":"hook.start","data":{"hookType":"agentStop"}}"#,
            ];
            std::fs::write(&log, lines.join("\n")).expect("write");
            let answer = format!(r#","transcript_path":{:?}"#, log.display().to_string());
            two.copilot_hook(shell, "Stop", &answer).await;
            let claude = two.claude;
            two.until("the answer", |two| two.messages(claude) == 2);
            let text = two.screen(claude);
            assert!(text.contains(r#"from="copilot@fix/totals""#), "{text}");
            assert!(text.contains("Twotestscoverit."), "{text}");
            assert!(!text.contains("startedyou"), "an answer is no work: {text}");
            assert!(text.contains(r#"reply_to="1""#), "{text}");
            assert!(!text.contains("Mychanges"), "it made none: {text}");
            // A turn for the user is not told of.
            let list = done(two.ask("claude", Tool::ListAgents).await);
            assert!(list.contains(r#""works_on":"Fix the totals""#), "{list}");
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"more""#)
                .await;
            two.copilot_hook(shell, "Stop", &answer).await;
            assert_eq!(two.messages(claude), 2);
            let list = done(two.ask("claude", Tool::ListAgents).await);
            assert!(!list.contains("Fix the totals"), "{list}");

            // More work from its leader is.
            let more = two
                .write("claude", "copilot@fix/totals", "And the tax")
                .await;
            done(more);
            two.wake_until(shell, "more work", |two| {
                two.screen(shell).matches("startedyou").count() >= 2
                    && two.waiting(shell) == Some(0)
            })
            .await;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            std::fs::write(tree.join("tax.rs"), "// tax\n").expect("write");
            let list = done(two.ask("claude", Tool::ListAgents).await);
            assert!(list.contains(r#""works_on":"And the tax""#), "{list}");
            // Still more waits for the end of its turn: nothing the user has
            // to see to, however long ago it started.
            two.ui.app.agent_starts.started_long_ago();
            done(two.write("claude", "copilot@fix/totals", "And docs").await);
            two.look().await;
            assert_eq!(two.waiting(shell), Some(1));
            assert!(!two.ui.flash().contains("not taken"), "{}", two.ui.flash());
            two.copilot_hook(shell, "Stop", &answer).await;
            // The leader is still at the first answer.
            assert_eq!(two.waiting(claude), Some(1));
            two.claude_reads().await;
            assert_eq!(two.waiting(claude), Some(0), "the second answer");
            two.until("it", |two| {
                two.screen(claude).contains("Mychangesareonfix/totals.")
            });
        });
    }

    #[test]
    fn a_turn_an_agent_starts_by_itself_is_told_of_too() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let (claude, shell) = (two.claude, two.started_at_work().await);
            let notice = r#","prompt":"<task-notification>done""#;
            let stop = r#","last_assistant_message":"Waiting for the build.""#;
            two.copilot_hook(shell, "Stop", stop).await;
            two.until("the turn", |two| two.messages(claude) == 2);
            two.claude_reads().await;
            // Told twice, the end of a turn is one report.
            two.copilot_hook(shell, "Stop", stop).await;
            assert_eq!((two.messages(claude), two.waiting(claude)), (2, Some(0)));

            two.copilot_hook(shell, "UserPromptSubmit", notice).await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"Built.""#)
                .await;
            two.until("what came of it", |two| two.messages(claude) == 4);
            assert!(two.screen(claude).contains("Built."));
            two.claude_reads().await;

            // Nor what goes on from the user's turn.
            for prompt in [r#","prompt":"why?""#, notice] {
                two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
                two.copilot_hook(shell, "Stop", stop).await;
            }
            assert_eq!((two.messages(claude), two.waiting(claude)), (4, Some(0)));

            // Or from a message that is none of the work.
            two.hook("codex", "UserPromptSubmit", "").await;
            done(two.write("codex", "copilot@fix/a", "Hello.").await);
            two.wake_until(shell, "the hello", |two| two.messages(shell) == 4)
                .await;
            for prompt in [r#","prompt":"<gf-message>""#, notice] {
                two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
                two.copilot_hook(shell, "Stop", stop).await;
            }
            assert_eq!((two.messages(claude), two.waiting(claude)), (4, Some(0)));
        });
    }

    #[test]
    fn an_agent_that_asked_another_one_is_done_after_its_answer() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let (claude, codex, shell) = (two.claude, two.codex, two.started("fix-a"));
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            let prompt = r#","prompt":"<gf-message>""#;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            let question = Tool::SendMessage {
                to: "codex@main".into(),
                text: "Which rate?".into(),
                reply_to: None,
            };
            done(two.copilot_asks(shell, question).await);
            two.until("the question", |two| two.messages(codex) == 2);
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"I asked.""#)
                .await;
            two.until("the first turn", |two| two.messages(claude) == 2);
            let text = two.screen(claude);
            assert!(text.contains("Ifcodex@mainanswers,Igoon"), "{text}");
            two.claude_reads().await;

            // The user's own turn there is still theirs.
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"why?""#)
                .await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"So.""#)
                .await;
            assert_eq!(two.messages(claude), 2);

            two.hook("codex", "UserPromptSubmit", "").await;
            done(two.write("codex", "copilot@fix/a", "20 percent.").await);
            two.wake_until(shell, "the answer", |two| {
                two.screen(shell).matches("20percent.").count() == 2
            })
            .await;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"Fixed.""#)
                .await;
            two.until("the second turn", |two| two.messages(claude) == 4);
            let text = two.screen(claude);
            assert!(text.contains("Fixed."), "{text}");
            assert_eq!(text.matches(r#"reply_to="1""#).count(), 4, "{text}");
            assert_eq!(text.matches("Igoon").count(), 2, "nobody owes it: {text}");
        });
    }

    #[test]
    fn an_agent_that_only_answered_another_one_waits_for_nobody() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let (claude, shell) = (two.claude, two.started_at_work().await);
            two.copilot_writes_and_ends(shell, Some(9)).await;
            two.until("the turn", |two| two.messages(claude) == 2);
            let text = two.screen(claude);
            assert!(!text.contains("codex@main"), "{text}");
            two.claude_reads().await;

            // What the other one writes back still belongs to the work.
            two.hook("codex", "UserPromptSubmit", "").await;
            done(two.write("codex", "copilot@fix/a", "And tax?").await);
            two.wake_until(shell, "more", |two| two.messages(shell) == 4)
                .await;
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"<gf-message>""#)
                .await;
            two.copilot_writes_and_ends(shell, Some(10)).await;
            two.until("that turn", |two| two.messages(claude) == 4);
            two.claude_reads().await;

            let end = BackendCommand::Write(b"\x04".to_vec());
            let _ = two
                .ui
                .send(Message::Terminal(BackendCall(shell, end)))
                .await;
            two.wake_until(shell, "its end", |two| {
                two.ui.app.agent_starts.leader_of(shell).is_none()
            })
            .await;
            two.look().await;
            assert_eq!(two.waiting(claude), Some(0));
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(two.messages(claude), 4, "no notice of its end");
        });
    }

    #[test]
    fn a_question_stays_open_though_its_sender_also_answered() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let (claude, shell) = (two.claude, two.started_at_work().await);
            let question = Tool::SendMessage {
                to: "codex@main".into(),
                text: "Which rate?".into(),
                reply_to: None,
            };
            done(two.copilot_asks(shell, question).await);
            two.copilot_writes_and_ends(shell, Some(9)).await;
            two.until("the turn", |two| two.messages(claude) == 2);
            let text = two.screen(claude);
            assert!(text.contains("Ifcodex@mainanswers,Igoon"), "{text}");
        });
    }

    #[test]
    fn tasks_that_came_together_are_all_named_in_the_answer() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let (claude, shell) = (two.claude, two.started_at_work().await);
            for text in ["And the tax", "And docs"] {
                done(two.write("claude", "copilot@fix/a", text).await);
            }
            let stop = r#","last_assistant_message":"Done.""#;
            two.copilot_hook(shell, "Stop", stop).await;
            two.until("the first answer", |two| two.messages(claude) == 2);
            let text = two.screen(claude);
            assert!(text.contains("Myturnonyourtaskisover."), "{text}");
            two.claude_reads().await;
            two.wake_until(shell, "both", |two| two.messages(shell) == 6)
                .await;
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"<gf-message>""#)
                .await;
            two.copilot_hook(shell, "Stop", stop).await;
            two.until("the second answer", |two| two.messages(claude) == 4);
            let text = two.screen(claude);
            assert!(
                text.contains("Myturnonthetasksinyourmessages2and3isover."),
                "{text}"
            );
            assert!(text.contains(r#"reply_to="3""#), "{text}");
        });
    }

    #[test]
    fn an_agent_whose_hooks_do_not_come_is_told_of_once() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let (claude, shell) = (two.claude, two.started("fix-a"));
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            two.look().await;
            assert_eq!(two.messages(claude), 0);
            two.ui.app.agent_starts.started_long_ago();
            two.look().await;
            assert!(
                two.ui.flash().contains("does not report"),
                "{}",
                two.ui.flash()
            );
            two.until("the notice", |two| two.messages(claude) == 2);
            assert!(two.screen(claude).contains("gfhearsnothingfromit"));
            two.ui.app.flash = None;
            two.look().await;
            assert_eq!(two.ui.flash(), "", "once");
            two.claude_reads().await;
            // They come after all.
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"<gf-message>""#)
                .await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"Late.""#)
                .await;
            two.until("its answer", |two| two.screen(claude).contains("Late."));
        });
    }

    #[test]
    fn a_task_whose_return_a_starting_agent_missed_is_sent_again() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let run = two.ui.app.agent_starts.stand_in.take().expect("a line");
            // Its terminal drops each Return at first.
            let deaf = "stty igncr; (sleep 3; stty -igncr </dev/tty) & printf";
            two.ui.app.agent_starts.stand_in = Some(run.replacen("printf", deaf, 1));
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            // `cat` says it again once it got the line.
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
        });
    }

    #[test]
    fn a_starting_agent_gets_no_return_unless_the_message_is_in_its_input() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            // As when a dialog came between a message and its Return: what
            // is before the cursor is not the message's end.
            let mut tabs = two.ui.app.tabs.iter();
            let at = tabs.position(|t| t.terminal.owns(shell)).expect("tab");
            let state = &mut two.ui.app.tabs[at].terminal;
            state.type_message(shell, "Trust this folder?".into());
            two.until("the text", |two| two.screen(shell).contains("Trustthis"));
            for _ in 0..3 {
                let state = &mut two.ui.app.tabs[at].terminal;
                assert!(state.submit_message(shell), "still due");
                assert!(state.holds_message(shell));
            }
            std::thread::sleep(Duration::from_millis(100));
            let asked = two.screen(shell).matches("Trustthis").count();
            assert_eq!(asked, 1, "`cat` would say it again after a Return");
            // The dialog is gone.
            let state = &mut two.ui.app.tabs[at].terminal;
            state.type_message(shell, " </gf-message>".into());
            two.until("the end", |two| two.messages_end(shell) == 3);
            let state = &mut two.ui.app.tabs[at].terminal;
            assert!(state.submit_message(shell));
            assert!(!state.holds_message(shell));
            two.until("the Return", |two| {
                two.screen(shell).matches("Trustthis").count() == 2
            });
        });
    }

    #[test]
    fn the_user_is_told_once_of_an_agent_that_does_not_take_its_task() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            // Asks something first: no empty input.
            let run = two.ui.app.agent_starts.stand_in.take().expect("a line");
            two.ui.app.agent_starts.stand_in = Some(run.replacen("❯ ", "Trust it? ", 1));
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            two.wake_until(shell, "it", |two| two.waiting(shell) == Some(1))
                .await;
            assert!(!two.ui.flash().contains("not taken"), "{}", two.ui.flash());
            two.ui.app.agent_starts.started_long_ago();
            two.look().await;
            assert!(two.ui.flash().contains("not taken"), "{}", two.ui.flash());
            two.ui.app.flash = None;
            two.look().await;
            assert_eq!(two.ui.flash(), "", "once");
        });
    }

    #[test]
    fn an_agent_that_wrote_before_it_was_done_is_still_reported() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"<gf-message>""#)
                .await;
            // It starts none of its own.
            let refused = two.copilot_asks(shell, start("fix/b", "copilot")).await;
            assert!(matches!(&refused, Reply::Refused(why) if why.contains("started you")));
            let list = done(two.copilot_asks(shell, Tool::ListAgents).await);
            assert!(!list.contains("can_start"), "{list}");
            let tool = Tool::SendMessage {
                to: "claude@main".into(),
                text: "Half of it is done.".into(),
                reply_to: Some(1),
            };
            done(two.copilot_asks(shell, tool).await);
            let claude = two.claude;
            two.until("its message", |two| two.messages(claude) == 2);
            two.claude_reads().await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"All is done.""#)
                .await;
            two.until("its answer", |two| two.messages(claude) == 4);
            assert!(two.screen(claude).contains("Allisdone."));
        });
    }

    fn stop(agent: &str) -> Tool {
        Tool::StopAgent {
            agent: agent.into(),
        }
    }

    #[test]
    fn going_to_the_tree_of_a_started_agent_shows_its_shell() {
        for in_tab in [true, false] {
            with_two(async |mut two| {
                let _bin = two.with_copilot();
                two.ui.app.state.layout.terminal_in_tab = in_tab;
                done(two.ask("claude", start("fix/a", "copilot")).await);
                let shell = two.started("fix-a");
                assert_eq!(two.ui.app.active, 0, "the user stays where they are");
                let _ = two.ui.app.select_tab(1);
                let terminal = &two.ui.app.tabs[1].terminal;
                assert!(terminal.visible());
                assert_eq!((terminal.has_tab(), terminal.id()), (in_tab, Some(shell)));
            });
        }
    }

    #[test]
    fn an_agent_started_in_the_tab_on_screen_only_adds_its_terminal_tab() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            two.ui.app.state.layout.terminal_in_tab = true;
            two.ui.app.tabs[0].terminal.set_mode(false);
            two.ui.app.tabs[0].terminal.hide();
            assert!(!two.ui.app.tabs[0].terminal.has_tab());
            done(two.ask("claude", start("main", "copilot")).await);
            let terminal = &two.ui.app.tabs[0].terminal;
            assert!(terminal.has_tab() && !terminal.visible());
        });
    }

    #[test]
    fn an_agent_ends_those_it_started() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let (claude, shell) = (two.claude, two.started_at_work().await);
            // Not another's, nor itself.
            for (who, address) in [("codex", "copilot@fix/a"), ("claude", "codex@main")] {
                let refused = two.ask(who, stop(address)).await;
                assert!(
                    matches!(&refused, Reply::Refused(why) if why.contains("only your own")),
                    "{refused:?}"
                );
            }
            let refused = two.copilot_asks(shell, stop("copilot@fix/a")).await;
            assert!(matches!(refused, Reply::Refused(_)));

            // At work: interrupted, then closed. Nothing comes of its turn.
            done(two.write("claude", "copilot@fix/a", "And docs").await);
            let told = done(two.ask("claude", stop("copilot@fix/a")).await);
            assert!(told.contains("It was at work"), "{told}");
            assert!(told.contains("had not read 1 of your messages"), "{told}");
            assert!(two.ui.flash().contains("Claude stopped Copilot in fix/a"));
            assert!(!two.ui.app.tabs[1].terminal.owns(shell));
            two.look().await;
            assert_eq!((two.waiting(claude), two.messages(claude)), (Some(0), 0));
            assert!(two.ui.app.tabs[1].repo.cwd().is_dir(), "its tree stays");

            // Its place is free, and one at rest goes at once.
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            let prompt = r#","prompt":"<gf-message>""#;
            two.copilot_hook(shell, "UserPromptSubmit", prompt).await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"Done.""#)
                .await;
            two.until("its answer", |two| two.messages(claude) == 2);
            let told = done(two.ask("claude", stop(" copilot@fix/a ")).await);
            assert!(!told.contains("at work"), "{told}");
            assert!(!two.ui.app.tabs[1].terminal.owns(shell));
        });
    }

    #[test]
    fn an_agent_the_user_works_with_is_theirs_to_end() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let shell = two.started_at_work().await;
            two.copilot_hook(shell, "Stop", r#","last_assistant_message":"Done.""#)
                .await;
            two.type_into(shell, b"and what about").await;
            two.until("the draft", |two| two.screen(shell).ends_with("whatabout"));
            let refused = |reply: Reply| match reply {
                Reply::Refused(why) => assert!(why.contains("user works with"), "{why}"),
                other => panic!("{other:?}"),
            };
            refused(two.ask("claude", stop("copilot@fix/a")).await);
            two.type_into(shell, b"\r").await;
            two.copilot_hook(shell, "UserPromptSubmit", r#","prompt":"and what about""#)
                .await;
            refused(two.ask("claude", stop("copilot@fix/a")).await);
            let mut tabs = two.ui.app.tabs.iter();
            assert!(tabs.any(|tab| tab.terminal.owns(shell)));
        });
    }

    #[test]
    fn an_agent_that_ends_before_its_answer_is_told_of() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            done(two.ask("claude", start("fix/a", "copilot")).await);
            let shell = two.started("fix-a");
            two.wake_until(shell, "its task", |two| two.messages(shell) == 2)
                .await;
            let end = BackendCommand::Write(b"\x04".to_vec());
            let _ = two
                .ui
                .send(Message::Terminal(BackendCall(shell, end)))
                .await;
            let claude = two.claude;
            two.wake_until(shell, "the notice", |two| two.messages(claude) == 2)
                .await;
            let text = two.screen(claude);
            assert!(text.contains(r#"from="gf""#), "{text}");
            assert!(text.contains("endedbeforeitfinished"), "{text}");
            // Its place is free again, its tree stays.
            assert!(two.ui.app.agent_starts.leader_of(shell).is_none());
            assert!(two.ui.app.tabs[1].repo.cwd().is_dir());
        });
    }

    #[test]
    fn what_cannot_be_started_is_refused_and_leaves_nothing() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let refusal = |reply: Reply| match reply {
                Reply::Refused(why) => why,
                other => panic!("{other:?}"),
            };
            for (tool, says) in [
                (start("fix/a", "gemini"), "claude, codex, copilot"),
                (start("fix a", "copilot"), "not a valid branch name"),
                (start("-b", "copilot"), "not a valid branch name"),
                (start("../../a", "copilot"), "not a valid branch name"),
            ] {
                let why = refusal(two.ask("claude", tool).await);
                assert!(why.contains(says), "{why}");
            }
            let nowhere = Tool::StartAgent {
                branch: "fix/a".into(),
                agent: "copilot".into(),
                task: "x".into(),
                from: Some("nowhere".into()),
                role: None,
            };
            let why = refusal(two.ask("claude", nowhere).await);
            assert!(why.contains("no branch `nowhere`"), "{why}");
            assert_eq!(two.ui.app.tabs.len(), 1);

            for branch in ["a", "b", "c"] {
                done(two.ask("claude", start(branch, "copilot")).await);
            }
            let why = refusal(two.ask("claude", start("a", "copilot")).await);
            assert!(why.contains("already"), "{why}");
            let why = refusal(two.ask("claude", start("d", "copilot")).await);
            assert!(why.contains("have 3 agents"), "{why}");
            assert_eq!(two.ui.app.tabs.len(), 4);
        });
    }

    #[test]
    fn a_tree_that_is_there_is_used_and_keeps_its_terminal() {
        with_two(async |mut two| {
            let _bin = two.with_copilot();
            let shown = two.ui.app.tabs[0].terminal.id();
            let reply = done(two.ask("claude", start("main", "copilot")).await);
            assert!(reply.contains("in the worktree of main"), "{reply}");
            let app = &two.ui.app;
            assert_eq!((app.tabs.len(), app.active), (1, 0));
            assert_eq!(
                app.tabs[0].terminal.id(),
                shown,
                "the shell on screen stays"
            );
        });
    }
}
