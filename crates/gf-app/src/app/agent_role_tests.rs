//! Roles the user picks and keeps: the "New Session" window and Settings'
//! list (agent_roles.rs). What agents start is in agent_message_tests.rs.

use crate::widgets::text_area;
use std::sync::Arc;

use gf_agent::install::HookState;
use gf_agent::register::ServerState;
use iced::widget::text_editor;

use super::keyboard_tests::{chord, command_enter, press, ready_to_commit, strike};
use super::ui_sweep::Ui;
use super::*;
use crate::features::new_session::{self, Choice};
use crate::features::settings_view::{AgentRow, Probe, roles};
use crate::features::{dialog, settings_view};
use crate::nav::Key;

/// An agent that is installed and connected.
pub(super) fn row(key: &str) -> AgentRow {
    AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(ServerState::Registered("gf-agent-mcp".into())),
    }
}

fn text(text: &str) -> text_area::Action {
    text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text.into()))).into()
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

/// Opens the window for the worktree of the active tab.
fn new_here(ui: &Ui) -> Message {
    let here = ui.app.tabs[ui.app.active].repo.cwd().to_path_buf();
    Message::AgentRole(agent_roles::Message::New(here))
}

async fn window(ui: &mut Ui, message: new_session::Message) {
    let _ = ui.send(Message::NewSession(message)).await;
}

async fn role(ui: &mut Ui, message: roles::Message) {
    settings(ui, settings_view::Message::Role(message)).await;
}

/// Settings at the roles.
async fn roles_page(ui: &mut Ui) {
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let roles = settings_view::Section::Roles;
    settings(ui, settings_view::Message::Section(roles)).await;
}

#[test]
fn settings_keep_change_and_delete_a_role() {
    with_ui(async |mut ui| {
        roles_page(&mut ui).await;
        let samples = ui.app.roles().len();
        assert!(ui.shows("example") && ui.shows("Delete"));
        ui.click("Duplicate").await;
        role(&mut ui, roles::Message::Name("Tester".into())).await;
        assert!(ui.shows("There is a role called Tester already"));
        chord(&mut ui, Shortcut::Save).await;
        assert!(ui.app.state.roles.is_empty(), "the name is taken");
        role(&mut ui, roles::Message::Name("Docs".into())).await;
        chord(&mut ui, Shortcut::Save).await;
        let saved = ui.app.state.roles.clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Docs");
        let copied = &ui.app.roles()[0].instructions;
        assert_eq!(saved[0].instructions, *copied, "the copied text");
        assert!(ui.shows("Saved"));

        let id = saved[0].id.clone();
        role(&mut ui, roles::Message::Name("Writer".into())).await;
        role(&mut ui, roles::Message::Save).await;
        assert!(ui.app.dialog.is_none(), "seen, and ⌘Z goes back");
        let kept = ui.app.role(&id).expect("the same role");
        assert_eq!(kept.name, "Writer");
        assert_eq!(ui.app.state.roles.len(), 1);

        role(&mut ui, roles::Message::Delete).await;
        assert!(ui.app.dialog.is_some(), "asked first");
        dialog(&mut ui, dialog::Message::Submit).await;
        assert!(ui.app.role(&id).is_none());
        assert_eq!(ui.app.roles().len(), samples);
    });
}

#[test]
fn a_sample_is_changed_and_deleted_for_good() {
    with_ui(async |mut ui| {
        roles_page(&mut ui).await;
        let before = ui.app.roles();
        role(&mut ui, roles::Message::Name("Critic".into())).await;
        role(&mut ui, roles::Message::Save).await;
        let now = ui.app.roles();
        assert_eq!(now.len(), before.len(), "in its place, not beside it");
        assert_eq!((&now[0].id, &*now[0].name), (&before[0].id, "Critic"));
        assert_eq!(now[0].instructions, before[0].instructions);

        role(&mut ui, roles::Message::Delete).await;
        assert!(ui.shows("cannot be brought back"));
        dialog(&mut ui, dialog::Message::Submit).await;
        assert_eq!(ui.app.roles(), before[1..]);
    });
}

#[test]
fn edits_to_a_role_outlive_settings_and_hold_the_quit() {
    with_ui(async |mut ui| {
        roles_page(&mut ui).await;
        chord(&mut ui, Shortcut::New).await;
        role(&mut ui, roles::Message::Name("Docs".into())).await;
        chord(&mut ui, Shortcut::Settings).await;
        assert!(!ui.app.settings_open);
        assert!(ui.flash().contains("Docs"), "{}", ui.flash());
        let _ = ui.app.request_quit();
        assert!(ui.shows("unsaved edits to the role Docs"));
        dialog(&mut ui, dialog::Message::Cancel).await;

        roles_page(&mut ui).await;
        assert!(ui.shows("Write the instructions first"));
        role(&mut ui, roles::Message::Discard).await;
        assert!(ui.app.dialog.is_some(), "asked first");
        dialog(&mut ui, dialog::Message::Submit).await;
        assert_eq!(ui.app.settings_page.roles.unsaved().count(), 0);
    });
}

#[test]
fn the_roles_are_walked_with_the_keys() {
    with_ui(async |mut ui| {
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let agents = settings_view::Section::Connections;
        settings(&mut ui, settings_view::Message::Section(agents)).await;
        let section = |ui: &Ui| ui.app.settings_page.section;
        // From the connections down to the roles, then into their list.
        assert!(!ui.app.settings_page.shows_roles());
        press(&mut ui, Key::Down).await;
        assert!(ui.app.settings_page.shows_roles());
        press(&mut ui, Key::Right).await;
        press(&mut ui, Key::Down).await;
        assert!(ui.app.settings_page.shows_roles());
        press(&mut ui, Key::Char('d')).await;
        assert!(ui.shows("Delete the role Tester?"), "the second one");
        dialog(&mut ui, dialog::Message::Cancel).await;
        press(&mut ui, Key::Left).await;
        assert_eq!(section(&ui), settings_view::Section::Roles);
        press(&mut ui, Key::Up).await;
        assert_eq!(section(&ui), agents, "out of the list: pages again");
    });
}

#[test]
fn a_role_is_written_with_the_keyboard_alone() {
    use iced::keyboard::{Key, Modifiers, key::Code, key::Named};
    async fn named(ui: &mut Ui, name: Named, code: Code) {
        let key = Key::Named(name);
        strike(ui, key.clone(), key, code, Modifiers::empty()).await;
    }
    with_ui(async |mut ui| {
        ui.moves_focus = true;
        roles_page(&mut ui).await;
        chord(&mut ui, Shortcut::New).await;
        ui.type_in("Docs").await;
        assert!(ui.app.pointer.field_at_key().is(roles::NAME_ID));
        named(&mut ui, Named::Tab, Code::Tab).await;
        ui.type_in("Brief").await;
        assert!(ui.app.pointer.field_at_key().is(roles::TEXT_ID));
        // Arrows are the text's there: the section stays.
        named(&mut ui, Named::ArrowDown, Code::ArrowDown).await;
        assert!(ui.app.settings_page.shows_roles());
        let z = Key::Character("z".into());
        let (cmd, shift) = (Modifiers::COMMAND, Modifiers::SHIFT);
        strike(&mut ui, z.clone(), z.clone(), Code::KeyZ, cmd).await;
        assert!(ui.shows("Write the instructions first"), "taken back");
        strike(&mut ui, z.clone(), z, Code::KeyZ, cmd | shift).await;
        chord(&mut ui, Shortcut::Save).await;
        assert_eq!(ui.app.state.roles[0].name, "Docs");
        assert_eq!(ui.app.state.roles[0].instructions, "Brief");

        // Escape leaves the text for the list first, then Settings.
        named(&mut ui, Named::Escape, Code::Escape).await;
        assert!(ui.app.settings_open && ui.app.settings_page.roles.in_list);
        named(&mut ui, Named::Escape, Code::Escape).await;
        assert!(!ui.app.settings_open);
    });
}

/// ⌫, ⌘Z and ⌘⇧Z in a field that holds "one two"; `text` reads it.
async fn edit_with_the_keys(ui: &mut Ui, text: impl Fn(&Ui) -> String) {
    use iced::keyboard::{Key, Modifiers, key::Code, key::Named};
    let back = Key::Named(Named::Backspace);
    let z = Key::Character("z".into());
    let (none, cmd) = (Modifiers::empty(), Modifiers::COMMAND);
    let undo = (&z, Code::KeyZ, cmd);
    for ((key, code, modifiers), left) in [
        ((&back, Code::Backspace, none), "one tw"),
        (undo, "one two"),
        ((&z, Code::KeyZ, cmd | Modifiers::SHIFT), "one tw"),
        (undo, "one two"),
        (undo, "one "),
        (undo, ""),
        (undo, ""),
    ] {
        strike(ui, key.clone(), key.clone(), code, modifiers).await;
        assert_eq!(text(ui), left, "{key:?} {modifiers:?}");
    }
}

#[test]
fn text_is_deleted_and_taken_back_with_the_keys() {
    use iced::keyboard::{Key, Modifiers, key::Code, key::Named};
    with_ui(async |mut ui| {
        ui.moves_focus = true;
        // The role's fields in Settings.
        roles_page(&mut ui).await;
        chord(&mut ui, Shortcut::New).await;
        let name = |ui: &Ui| ui.app.settings_page.roles.written().0.to_owned();
        let instructions = |ui: &Ui| ui.app.settings_page.roles.written().1.to_owned();
        ui.type_in("one two").await;
        edit_with_the_keys(&mut ui, name).await;
        let tab = Key::Named(Named::Tab);
        strike(&mut ui, tab.clone(), tab, Code::Tab, Modifiers::empty()).await;
        ui.type_in("one two").await;
        edit_with_the_keys(&mut ui, instructions).await;

        // The app's own ⌘ keys leave no letter behind.
        ui.type_in("one two").await;
        let s = Key::Character("s".into());
        strike(&mut ui, s.clone(), s, Code::KeyS, Modifiers::COMMAND).await;
        assert_eq!(instructions(&ui), "one two");
        #[cfg(target_os = "macos")]
        for (modifiers, left) in [(Modifiers::ALT, "one "), (Modifiers::COMMAND, "")] {
            let back = Key::Named(Named::Backspace);
            strike(&mut ui, back.clone(), back, Code::Backspace, modifiers).await;
            assert_eq!(instructions(&ui), left);
        }
        chord(&mut ui, Shortcut::Settings).await;

        // Those of New Session.
        ui.app.settings_page.agents = vec![row("claude")];
        let _ = ui.send(new_here(&ui)).await;
        window(&mut ui, new_session::Message::Role(Choice::Written)).await;
        let written = |ui: &Ui| {
            let window = ui.app.new_session.as_ref().expect("open");
            let (name, instructions) = window.written_text();
            (name.to_owned(), instructions.to_owned())
        };
        ui.type_in("one two").await;
        edit_with_the_keys(&mut ui, |ui| written(ui).1).await;
        window(&mut ui, new_session::Message::Keep).await;
        ui.type_in("one two").await;
        edit_with_the_keys(&mut ui, |ui| written(ui).0).await;
    });
}

/// The commit box, ready to commit, is drawn behind both windows.
#[test]
fn command_enter_in_a_window_does_not_commit_behind_it() {
    use crate::features::commit_box;
    with_ui(async |mut ui| {
        ui.moves_focus = true;
        let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
        ready_to_commit(&mut ui).await;
        let _ = ui.click("▸ details").await;
        assert!(ui.shows("▾ details"));
        let head = ui.fixture.repo.head();

        roles_page(&mut ui).await;
        chord(&mut ui, Shortcut::New).await;
        role(&mut ui, roles::Message::Name("Docs".into())).await;
        let brief = roles::Message::Text(text("Brief"));
        role(&mut ui, brief).await;
        command_enter(&mut ui).await;
        assert_eq!(ui.app.state.roles.len(), 1, "saved");
        assert_eq!(ui.fixture.repo.head(), head, "Settings");
        chord(&mut ui, Shortcut::Settings).await;

        ui.app.settings_page.agents = vec![row("claude")];
        let _ = ui.send(new_here(&ui)).await;
        window(&mut ui, new_session::Message::Role(Choice::Written)).await;
        command_enter(&mut ui).await;
        assert!(ui.app.new_session.is_some(), "nothing is written yet");
        assert_eq!(ui.fixture.repo.head(), head, "New Session");
        // Nor when something else asks for it.
        let submit = commit_box::Message::Submit { amend: false };
        let _ = ui.send(Message::Commit(submit)).await;
        assert_eq!(ui.fixture.repo.head(), head, "New Session");

        window(&mut ui, new_session::Message::Cancel).await;
        command_enter(&mut ui).await;
        let parent = ui.fixture.repo.git(&["rev-parse", "HEAD^"]);
        assert_eq!(parent.trim(), head, "with no window, one commit");
    });
}

#[test]
fn the_window_leads_to_the_roles_or_to_the_agents_it_lacks() {
    with_ui(async |mut ui| {
        for found in [true, false] {
            let all = gf_agent::provider::ALL.into_iter().map(|p| {
                let row = row(p.key);
                settings_view::AgentRow { found, ..row }
            });
            ui.app.settings_page.agents = all.collect();
            let _ = ui.send(new_here(&ui)).await;
            window(&mut ui, new_session::Message::ManageRoles).await;
            assert!(ui.app.settings_open);
            let page = if found {
                settings_view::Section::Roles
            } else {
                settings_view::Section::Connections
            };
            assert_eq!(ui.app.settings_page.section, page);
            assert_eq!(ui.app.settings_page.shows_roles(), found);
            chord(&mut ui, Shortcut::Escape).await;
            window(&mut ui, new_session::Message::Cancel).await;
        }
    });
}

#[test]
fn the_window_holds_start_back_until_a_written_role_is_complete() {
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![row("claude")];
        let _ = ui.send(new_here(&ui)).await;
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
        assert!(ui.app.state.roles.is_empty(), "nothing was saved");
    });
}

#[cfg(target_os = "macos")]
#[test]
fn the_menus_start_the_last_agent_with_enter_and_no_role() {
    use super::agent_message_tests::stand_in;
    use crate::nav::Nav;
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![row("claude"), row("codex")];
        ui.app.state.last_agent = Some("codex".into());
        let main = ui.app.tabs[0].repo.cwd().to_path_buf();
        let card = crate::features::worktrees::Message::StartAgentAt(main);
        for open in [Message::NewMenu, Message::Worktrees(card)] {
            let _ = ui.send(open).await;
            let menu = ui.app.menu.as_ref().expect("a menu");
            assert_eq!(menu.chosen(), Some("Codex"));
            let labels = menu.labels();
            for listed in ["Claude Code", "Codex", "session as a role…"] {
                assert!(labels.iter().any(|l| l == listed), "{labels:?}");
            }
        }
        let (_bin, run) = stand_in("codex");
        ui.app.agent_starts.stand_in = Some(run);
        let enter = super::focus::KeyInput {
            shortcut: None,
            menu: Some(crate::features::context_menu::Key::Enter),
            nav: Some(Nav::plain(Key::Enter)),
            chord: None,
        };
        let _ = ui.send(Message::KeyInput(enter)).await;
        assert!(ui.app.new_session.is_none(), "no window");
        assert!(ui.app.tabs[0].terminal.has_shells(), "started at once");
    });
}

#[test]
fn the_window_is_worked_with_the_keys() {
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![row("claude")];
        let _ = ui.send(new_here(&ui)).await;
        // It opens on Role: its list, and past the roles to "Write your own…".
        let down = ui.app.roles().len() + 1;
        for key in std::iter::once(Key::Space)
            .chain(std::iter::repeat_n(Key::Down, down))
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

/// As many more roles as it takes for a list to scroll.
fn save_roles(ui: &mut Ui, count: usize) {
    for n in 1..=count {
        ui.app.state.save_role(crate::app_state::SavedRole {
            id: format!("r{n}"),
            name: format!("Role no. {n}."),
            instructions: "Brief".into(),
        });
    }
}

#[test]
fn the_list_of_the_window_scrolls_with_the_keys() {
    with_ui(async |mut ui| {
        ui.scrolls = true;
        save_roles(&mut ui, 8);
        ui.app.settings_page.agents = vec![row("claude")];
        let _ = ui.send(new_here(&ui)).await;
        press(&mut ui, Key::Space).await;
        let last = "Write your own…";
        assert!(ui.shows("Reviewer") && !ui.shows(last));
        let rows = ui.app.roles().len() + 1;
        for _ in 0..rows {
            press(&mut ui, Key::Down).await;
        }
        assert!(ui.shows(last) && !ui.shows("Reviewer"));
        // One that is in view already moves nothing.
        let seen = |ui: &Ui| ui.targets().iter().map(|t| t.at.y).collect::<Vec<_>>();
        let before = seen(&ui);
        press(&mut ui, Key::Up).await;
        assert_eq!(seen(&ui), before);
        for _ in 1..rows {
            press(&mut ui, Key::Up).await;
        }
        assert!(ui.shows("Reviewer") && !ui.shows(last));

        // It opens at the one that is picked.
        chord(&mut ui, Shortcut::Escape).await;
        window(
            &mut ui,
            new_session::Message::Role(Choice::Saved("r8".into())),
        )
        .await;
        press(&mut ui, Key::Space).await;
        let named = |t: &&super::ui_sweep::Target| t.label == "Role no. 8.";
        let shown = ui.targets().iter().filter(named).count();
        assert_eq!(shown, 2, "the picked one, and its row");
    });
}

#[test]
fn the_roles_of_settings_scroll_with_the_keys() {
    with_ui(async |mut ui| {
        ui.scrolls = true;
        save_roles(&mut ui, 60);
        roles_page(&mut ui).await;
        let last = "Role no. 60.";
        assert!(ui.shows("Tester") && !ui.shows(last));
        press(&mut ui, Key::Right).await;
        for _ in 1..ui.app.roles().len() {
            press(&mut ui, Key::Down).await;
        }
        assert!(ui.shows(last) && !ui.shows("Tester"));
        for _ in 1..ui.app.roles().len() {
            press(&mut ui, Key::Up).await;
        }
        assert!(ui.shows("Tester") && !ui.shows(last));
        // A new one is listed last.
        chord(&mut ui, Shortcut::New).await;
        assert!(ui.shows("Untitled"));
        // Left there, the list opens there.
        role(&mut ui, roles::Message::Name("Docs".into())).await;
        chord(&mut ui, Shortcut::Settings).await;
        chord(&mut ui, Shortcut::Settings).await;
        assert!(ui.shows("Docs") && !ui.shows("Tester"));
    });
}

/// The files of a role can take a while: by then another window may be open.
#[test]
fn a_role_prepared_for_a_window_that_was_closed_starts_nothing() {
    with_ui(async |mut ui| {
        ui.app.settings_page.agents = vec![row("claude"), row("codex")];
        let reviewer = Choice::Saved("builtin-reviewer".into());
        let _ = ui.send(new_here(&ui)).await;
        window(&mut ui, new_session::Message::Role(reviewer)).await;
        let start = Message::NewSession(new_session::Message::Start);
        let prepared = ui.app.update(start);
        window(&mut ui, new_session::Message::Cancel).await;
        assert!(ui.app.new_session.is_none());

        let _ = ui.send(new_here(&ui)).await;
        window(&mut ui, new_session::Message::Agent("codex")).await;
        let _ = ui.finish(prepared).await;
        let open = ui.app.new_session.as_ref().expect("still open");
        assert_eq!(open.agent(), Some("codex"));
        assert!(!ui.app.tabs[0].terminal.has_shells());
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

    use super::super::agent_message_tests::stand_in;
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
            let _ = ui.send(new_here(&ui)).await;
            let reviewer = Choice::Saved("builtin-reviewer".into());
            window(&mut ui, new_session::Message::Role(reviewer)).await;
            window(&mut ui, new_session::Message::Start).await;
            assert!(ui.app.new_session.is_none());
            assert_eq!(ui.app.state.last_agent.as_deref(), Some("claude"));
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

    /// A notice was clicked: the agent waits for an answer in its shell.
    #[test]
    fn a_clicked_notice_leads_out_from_under_the_window_which_keeps_its_text() {
        with_ui(async |mut ui| {
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let shell = ui.app.tabs[0].terminal.id().expect("a shell");
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            assert!(!ui.app.tabs[0].terminal.visible());
            ui.app.settings_page.agents = vec![row("claude")];

            let _ = ui.send(new_here(&ui)).await;
            window(&mut ui, new_session::Message::Role(Choice::Written)).await;
            let brief = new_session::Message::Instructions(text("Be brief"));
            window(&mut ui, brief).await;
            let _ = ui.send(Message::NoticeClicked(shell)).await;
            assert!(ui.app.new_session.is_none());
            assert!(ui.app.tabs[0].terminal.visible());
            assert!(ui.flash().contains("kept"), "{}", ui.flash());

            let _ = ui.send(new_here(&ui)).await;
            let open = ui.app.new_session.as_ref().expect("open");
            assert_eq!(open.written_text().1, "Be brief");
            // Once: closed, it is gone.
            window(&mut ui, new_session::Message::Cancel).await;
            let _ = ui.send(new_here(&ui)).await;
            let open = ui.app.new_session.as_ref().expect("open");
            assert_eq!(open.written_text().1, "");
            // With nothing written there is nothing to keep.
            ui.app.flash = None;
            let _ = ui.send(Message::NoticeClicked(shell)).await;
            assert!(ui.app.new_session.is_none());
            assert!(!ui.flash().contains("kept"), "{}", ui.flash());
        });
    }

    #[test]
    fn a_written_role_is_saved_and_typed_where_the_agent_takes_no_file() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("antigravity")];
            let (_bin, run) = stand_in("agy");
            ui.app.agent_starts.stand_in = Some(run);
            let _ = ui.send(new_here(&ui)).await;
            window(&mut ui, new_session::Message::Role(Choice::Written)).await;
            window(
                &mut ui,
                new_session::Message::Instructions(text("Speak in rhymes")),
            )
            .await;
            window(&mut ui, new_session::Message::Keep).await;
            window(&mut ui, new_session::Message::Name("Poet".into())).await;
            window(&mut ui, new_session::Message::Start).await;
            assert_eq!(ui.app.state.roles[0].name, "Poet");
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
    fn a_role_changed_in_the_window_reaches_the_agent_and_not_the_settings() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("antigravity")];
            let (_bin, run) = stand_in("agy");
            ui.app.agent_starts.stand_in = Some(run);
            let docs = ui.app.save_role(None, "Docs", "Write the docs.");
            let _ = ui.send(new_here(&ui)).await;
            let pick = Choice::Saved(docs.id.clone());
            window(&mut ui, new_session::Message::Role(pick)).await;
            let more = new_session::Message::Instructions(text("Only the tests. "));
            window(&mut ui, more).await;
            assert!(ui.shows("Changed for this session only"));
            window(&mut ui, new_session::Message::Start).await;
            until(&mut ui, "the role", |ui| {
                let shell = ui.app.tabs[0].terminal.id().expect("a shell");
                let screen = ui.app.tabs[0].terminal.screen_text(shell);
                screen.contains("Only the tests.")
            })
            .await;
            assert_eq!(card_role(&ui), Some("Docs"));
            assert_eq!(ui.app.role(&docs.id), Some(docs), "the role stays");
        });
    }

    #[test]
    fn a_role_is_not_typed_to_another_agent_in_the_shell() {
        with_ui(async |mut ui| {
            ui.app.settings_page.agents = vec![row("antigravity")];
            // Claude holds the shell where Antigravity was to start.
            let (_bin, run) = stand_in("claude");
            ui.app.agent_starts.stand_in = Some(run);
            let _ = ui.send(new_here(&ui)).await;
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
        for theme in ["studio-dark", "studio-light", "dark"] {
            with_ui(async |mut ui| {
                ui.app.set_theme(theme);
                let hook = || {
                    let none = gf_agent::install::HookState::Absent;
                    crate::features::settings_view::Probe::Known(none)
                };
                let (mut missing, mut unconnected) = (row("antigravity"), row("copilot"));
                missing.found = false;
                (missing.hook, unconnected.hook) = (hook(), hook());
                ui.app.settings_page.agents =
                    vec![row("claude"), row("codex"), unconnected, missing];
                let (_bin, run) = stand_in("claude");
                ui.app.agent_starts.stand_in = Some(run);
                let shot = |ui: &mut Ui, name: &str| {
                    ui.settle();
                    ui.shoot(&dir, &format!("{theme}-{name}"));
                };
                let _ = ui.send(Message::NewMenu).await;
                shot(&mut ui, "plus-menu");
                let main = ui.app.tabs[0].repo.cwd().to_path_buf();
                let start = crate::features::worktrees::Message::StartAgentAt(main);
                let _ = ui.send(Message::Worktrees(start)).await;
                shot(&mut ui, "card-menu");
                let _ = ui.send(Message::Key(Shortcut::Escape)).await;
                let _ = ui.send(new_here(&ui)).await;
                shot(&mut ui, "window");
                let toggle = new_session::Message::Toggle(new_session::Control::Agent);
                window(&mut ui, toggle).await;
                shot(&mut ui, "window-agents");
                window(&mut ui, new_session::Message::Agent("copilot")).await;
                shot(&mut ui, "window-unconnected");
                dialog(&mut ui, dialog::Message::Cancel).await;
                window(&mut ui, new_session::Message::Agent("claude")).await;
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
                let more = new_session::Message::Instructions(text("Only the tests. "));
                window(&mut ui, more).await;
                shot(&mut ui, "window-reviewer-changed");
                window(&mut ui, new_session::Message::Start).await;
                until(&mut ui, "the card", |ui| card_role(ui) == Some("Reviewer")).await;
                let trees = worktrees::RefsMode::Worktrees;
                let _ = ui.send(Message::RefsMode(trees)).await;
                shot(&mut ui, "card");
                let _ = ui.send(Message::Key(Shortcut::Settings)).await;
                let agents = settings_view::Section::Connections;
                settings(&mut ui, settings_view::Message::Section(agents)).await;
                shot(&mut ui, "settings-agents");
                let roles = settings_view::Section::Roles;
                settings(&mut ui, settings_view::Message::Section(roles)).await;
                shot(&mut ui, "roles-samples");
                role(&mut ui, roles::Message::New).await;
                shot(&mut ui, "roles-new");
                let docs = "Keep the documents true to the code.\n\nRead both first.";
                role(&mut ui, roles::Message::Name("Docs writer".into())).await;
                role(&mut ui, roles::Message::Text(text(docs))).await;
                role(&mut ui, roles::Message::Save).await;
                shot(&mut ui, "roles-saved");
                role(&mut ui, roles::Message::Duplicate).await;
                role(&mut ui, roles::Message::Name("Tester".into())).await;
                shot(&mut ui, "roles-name-taken");
                let docs = ui.app.state.roles[0].id.clone();
                let pick = roles::Pick::Kept(docs);
                role(&mut ui, roles::Message::Pick(pick)).await;
                role(&mut ui, roles::Message::Text(text("Be brief. "))).await;
                shot(&mut ui, "roles-edited");
            });
        }
    }
}
