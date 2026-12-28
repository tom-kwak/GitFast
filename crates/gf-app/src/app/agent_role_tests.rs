//! Roles the user picks and keeps: the "New session" window and Settings'
//! list (agent_roles.rs). What agents start is in agent_message_tests.rs.

use std::sync::Arc;

use iced::widget::text_editor;

use super::keyboard_tests::{chord, press};
use super::ui_sweep::Ui;
use super::*;
use crate::features::new_session::{self, Choice};
use crate::features::{dialog, settings_view};
use crate::nav::Key;

fn text(text: &str) -> text_editor::Action {
    text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text.into())))
}

/// Settings and shells start work on a runtime of their own: not inside a
/// tokio test.
fn with_ui(test: impl AsyncFnOnce(Ui)) {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async { test(Ui::open().await).await });
}

async fn settings(ui: &mut Ui, message: settings_view::Message) {
    let _ = ui.send(Message::Settings(message)).await;
}

async fn dialog(ui: &mut Ui, message: dialog::Message) {
    let _ = ui.send(Message::Dialog(message)).await;
}

async fn window(ui: &mut Ui, message: new_session::Message) {
    let _ = ui.send(Message::NewSession(message)).await;
}

#[test]
fn settings_keep_change_and_delete_a_role() {
    with_ui(async |mut ui| {
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let section = settings_view::Section::Agents;
        settings(&mut ui, settings_view::Message::Section(section)).await;
        assert!(ui.shows("New role") && ui.shows("Duplicate"));
        assert!(!ui.shows("Delete"), "a built-in one stays");

        let copy = settings_view::Message::CopyRole("builtin-reviewer".into());
        settings(&mut ui, copy).await;
        dialog(&mut ui, dialog::Message::Field(0, "Tester".into())).await;
        dialog(&mut ui, dialog::Message::Submit).await;
        assert!(ui.app.dialog.is_some(), "the name is taken");
        dialog(&mut ui, dialog::Message::Field(0, "Docs".into())).await;
        dialog(&mut ui, dialog::Message::Submit).await;
        assert!(ui.app.dialog.is_none());
        let saved = ui.app.settings.roles.clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Docs");
        assert!(saved[0].instructions.contains("Review"), "the copied text");
        let listed = &ui.app.settings_page.roles;
        assert!(listed.iter().any(|r| r.name == "Docs"));

        let id = saved[0].id.clone();
        settings(&mut ui, settings_view::Message::EditRole(id.clone())).await;
        dialog(&mut ui, dialog::Message::Field(0, "Writer".into())).await;
        dialog(&mut ui, dialog::Message::Submit).await;
        let role = ui.app.role(&id).expect("the same role");
        assert_eq!(role.name, "Writer");

        settings(&mut ui, settings_view::Message::DeleteRole(id.clone())).await;
        assert!(ui.app.dialog.is_some(), "asked first");
        dialog(&mut ui, dialog::Message::Submit).await;
        assert!(ui.app.role(&id).is_none());
        assert!(ui.app.settings_page.roles.iter().all(|r| r.id != id));
    });
}

#[test]
fn the_window_holds_start_back_until_a_written_role_is_complete() {
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![super::agent_message_tests::row("claude")];
        let _ = ui
            .send(Message::AgentRole(agent_roles::Message::NewHere))
            .await;
        assert!(ui.app.new_session.is_some());
        window(&mut ui, new_session::Message::Role(Choice::Written)).await;
        window(&mut ui, new_session::Message::Start).await;
        let open = ui.app.new_session.as_ref().expect("still open");
        assert!(open.blocked().is_some());
        assert!(!ui.app.tabs[0].terminal.has_shells());

        window(
            &mut ui,
            new_session::Message::Instructions(text("Be brief")),
        )
        .await;
        window(&mut ui, new_session::Message::Keep).await;
        window(&mut ui, new_session::Message::Name("reviewer".into())).await;
        let open = ui.app.new_session.as_ref().expect("still open");
        assert!(open.blocked().is_some(), "the name is taken");

        let _ = ui.send(Message::Key(Shortcut::Escape)).await;
        assert!(ui.app.settings.roles.is_empty(), "nothing was saved");
    });
}

#[test]
fn the_window_is_worked_with_the_keys() {
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![super::agent_message_tests::row("claude")];
        let _ = ui
            .send(Message::AgentRole(agent_roles::Message::NewHere))
            .await;
        // To Role, its list, and down to "Write your own…".
        for key in [Key::Tab, Key::Space]
            .into_iter()
            .chain([Key::Down; 4])
            .chain([Key::Enter])
        {
            press(&mut ui, key).await;
        }
        let open = ui.app.new_session.as_ref().expect("open");
        assert!(open.blocked().is_some(), "nothing is written yet");
        chord(&mut ui, Shortcut::Escape).await;
        assert!(ui.app.new_session.is_none());
    });
}

#[test]
fn a_role_that_cannot_be_prepared_for_a_session_is_asked_about() {
    with_ui(async |mut ui| {
        let resume = agent_roles::Resume {
            path: ui.app.tabs[0].repo.cwd().to_owned(),
            key: "claude",
            session: "s".into(),
            cwd: ui.app.tabs[0].repo.cwd().to_owned(),
        };
        let failed = agent_roles::Message::Resumed(resume, Err("disk full".into()));
        let _ = ui.send(Message::AgentRole(failed)).await;
        assert!(ui.app.dialog.is_some());
        assert!(!ui.app.tabs[0].terminal.has_shells(), "not yet");
    });
}

/// With shells: the programs that stand in for the agents.
#[cfg(target_os = "macos")]
mod shells {
    use std::time::{Duration, Instant};

    use iced_term::BackendCommand;
    use iced_term::Event::BackendCall;

    use super::super::agent_message_tests::{row, stand_in};
    use super::*;

    /// Until `done`, with the wakeups that the output of the shell causes.
    async fn until(ui: &mut Ui, what: &str, done: impl Fn(&Ui) -> bool) {
        let start = Instant::now();
        while !done(ui) {
            assert!(start.elapsed() < Duration::from_secs(20), "waiting: {what}");
            if let Some(shell) = ui.app.tabs[0].terminal.id() {
                ui.app.tabs[0].terminal.drain(shell);
                let output =
                    BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup);
                let _ = ui.send(Message::Terminal(BackendCall(shell, output))).await;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn card_role(ui: &Ui) -> Option<&str> {
        ui.app.agent_cards.first()?.role.as_deref()
    }

    #[test]
    fn a_session_starts_with_the_chosen_role_and_is_remembered_with_it() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("claude")];
            let (_bin, run) = stand_in("claude");
            ui.app.agent_starts.stand_in = Some(run);
            let _ = ui
                .send(Message::AgentRole(agent_roles::Message::NewHere))
                .await;
            let reviewer = Choice::Saved("builtin-reviewer".into());
            window(&mut ui, new_session::Message::Role(reviewer)).await;
            window(&mut ui, new_session::Message::Start).await;
            assert!(ui.app.new_session.is_none());
            assert_eq!(
                ui.app.settings.terminal.last_agent.as_deref(),
                Some("claude")
            );
            until(&mut ui, "the card", |ui| card_role(ui) == Some("Reviewer")).await;

            let shell = ui.app.tabs[0].terminal.id().expect("a shell");
            let payload = r#"{"session_id":"s","hook_event_name":"UserPromptSubmit","prompt":"go","cwd":"/a"}"#;
            let event = gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: payload.into(),
            };
            let _ = ui.send(Message::Agent(event)).await;
            let record = ui.app.agent_session("claude", "s").expect("kept");
            let role = record.role.as_ref().expect("with its role");
            assert_eq!(role.id.as_deref(), Some("builtin-reviewer"));
        });
    }

    #[test]
    fn a_written_role_is_saved_and_typed_where_the_agent_takes_no_file() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("antigravity")];
            let (_bin, run) = stand_in("agy");
            ui.app.agent_starts.stand_in = Some(run);
            let _ = ui
                .send(Message::AgentRole(agent_roles::Message::NewHere))
                .await;
            window(&mut ui, new_session::Message::Role(Choice::Written)).await;
            window(
                &mut ui,
                new_session::Message::Instructions(text("Speak in rhymes")),
            )
            .await;
            window(&mut ui, new_session::Message::Keep).await;
            window(&mut ui, new_session::Message::Name("Poet".into())).await;
            window(&mut ui, new_session::Message::Start).await;
            assert_eq!(ui.app.settings.roles[0].name, "Poet");
            until(&mut ui, "the role", |ui| {
                let shell = ui.app.tabs[0].terminal.id().expect("a shell");
                let screen = ui.app.tabs[0].terminal.screen_text(shell);
                // As typed, and once more from `cat` after Return.
                screen.matches("</gf-role>").count() == 2
            })
            .await;
            assert_eq!(card_role(&ui), Some("Poet"));
        });
    }

    #[test]
    fn a_role_is_not_typed_to_another_agent_in_the_shell() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("antigravity")];
            // Claude holds the shell where Antigravity was to start.
            let (_bin, run) = stand_in("claude");
            ui.app.agent_starts.stand_in = Some(run);
            let _ = ui
                .send(Message::AgentRole(agent_roles::Message::NewHere))
                .await;
            let reviewer = Choice::Saved("builtin-reviewer".into());
            window(&mut ui, new_session::Message::Role(reviewer)).await;
            window(&mut ui, new_session::Message::Start).await;
            until(&mut ui, "the role is dropped", |ui| {
                let terminal = &ui.app.tabs[0].terminal;
                terminal.unsent_roles().next().is_none()
            })
            .await;
            let shell = ui.app.tabs[0].terminal.id().expect("a shell");
            let screen = ui.app.tabs[0].terminal.screen_text(shell);
            assert!(!screen.contains("gf-role"), "{screen}");
            assert!(ui.flash().contains("Reviewer"), "{}", ui.flash());
        });
    }

    /// Draws the window, the menus, Settings' list and a card with a role.
    /// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_roles`.
    #[test]
    #[ignore = "writes screenshots; run by hand"]
    fn shots_of_roles() {
        let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot dir");
        for theme in ["studio-dark", "studio-light"] {
            with_ui(async |mut ui| {
                ui.app.set_theme(theme);
                let mut missing = row("antigravity");
                missing.found = false;
                missing.hook = crate::features::settings_view::Probe::Checking;
                ui.app.settings_page.agents = vec![row("claude"), row("codex"), missing];
                let (_bin, run) = stand_in("claude");
                ui.app.agent_starts.stand_in = Some(run);
                let shot = |ui: &mut Ui, name: &str| {
                    ui.settle();
                    ui.shoot(&dir, &format!("{theme}-{name}"));
                };
                let _ = ui.send(Message::NewMenu).await;
                shot(&mut ui, "plus-menu");
                let _ = ui.send(Message::Key(Shortcut::Escape)).await;
                let _ = ui
                    .send(Message::AgentRole(agent_roles::Message::NewHere))
                    .await;
                shot(&mut ui, "window");
                let toggle = new_session::Message::Toggle(new_session::Control::Agent);
                window(&mut ui, toggle).await;
                shot(&mut ui, "window-agents");
                window(&mut ui, new_session::Message::CloseList).await;
                let toggle = new_session::Message::Toggle(new_session::Control::Role);
                window(&mut ui, toggle).await;
                shot(&mut ui, "window-roles");
                window(&mut ui, new_session::Message::Role(Choice::Written)).await;
                shot(&mut ui, "window-write-empty");
                let long = "Review the change for bugs.\nReport each with its file and line.";
                window(&mut ui, new_session::Message::Instructions(text(long))).await;
                window(&mut ui, new_session::Message::Keep).await;
                window(&mut ui, new_session::Message::Name("Reviewer".into())).await;
                shot(&mut ui, "window-name-taken");
                let reviewer = Choice::Saved("builtin-reviewer".into());
                window(&mut ui, new_session::Message::Role(reviewer)).await;
                shot(&mut ui, "window-reviewer");
                window(&mut ui, new_session::Message::Start).await;
                until(&mut ui, "the card", |ui| card_role(ui) == Some("Reviewer")).await;
                let trees = worktrees::RefsMode::Worktrees;
                let _ = ui.send(Message::RefsMode(trees)).await;
                shot(&mut ui, "card");
                let _ = ui.send(Message::Key(Shortcut::Settings)).await;
                let section = settings_view::Section::Agents;
                settings(&mut ui, settings_view::Message::Section(section)).await;
                let copy = settings_view::Message::CopyRole("builtin-tester".into());
                settings(&mut ui, copy).await;
                shot(&mut ui, "new-role");
                dialog(&mut ui, dialog::Message::Submit).await;
                shot(&mut ui, "settings");
            });
        }
    }
}
