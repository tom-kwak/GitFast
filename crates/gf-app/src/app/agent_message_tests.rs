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

fn row(key: &str) -> AgentRow {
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
        let text = self.ui.app.tabs[0].terminal.screen_text(shell);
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

/// Copilot and Codex name their session with their first prompt.
#[cfg(target_os = "macos")]
#[test]
fn an_agent_that_was_just_started_is_there_and_takes_a_message() {
    with_two(async |mut two| {
        two.ui.app.settings_page.agents.push(row("copilot"));
        // A program of that name. A copy of the system's needs a signature.
        let bin = tempfile::tempdir().expect("folder");
        let program = bin.path().join("copilot");
        std::fs::copy("/bin/cat", &program).expect("copy");
        let signed = std::process::Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&program)
            .output()
            .expect("codesign");
        assert!(signed.status.success(), "{signed:?}");

        let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
        let run = format!("clear; sh -c 'printf \"❯ \"; exec {}'\r", program.display());
        two.type_into(shell, run.as_bytes()).await;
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
        assert!(!shells.submit_message(codex), "sent");
        assert!(!shells.submit_message(codex), "and only once");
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
    assert!(ui.shows("list_agents, send_message"));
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
    assert!(!ui.shows("Add gf's hook"), "the hook is there");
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
            ];
            let tree = |name: &str| base.join(name);
            for (n, (key, place, task, event, command)) in agents.into_iter().enumerate() {
                let shell = open_shell(&mut two.ui, Shortcut::NewTerminal).await;
                let shells = &mut two.ui.app.tabs[0].terminal;
                shells.show_session(shell, key, &format!("shot{n}"));
                for raw in [
                    serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": task}),
                    serde_json::json!({
                        "hook_event_name": event,
                        "tool_name": "Bash",
                        "tool_input": {"command": command},
                    }),
                ] {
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
        });
    }
}
