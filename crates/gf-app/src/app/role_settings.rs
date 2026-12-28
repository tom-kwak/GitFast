//! Settings → AGENTS → Roles: runs what the page asks for (features/settings_view/
//! roles.rs) and gives it its keys. Where roles are kept is in roles.rs.

use gf_agent::role::{self, Role};
use iced::Task;
use iced::advanced::widget::operate;
use iced::advanced::widget::operation::focusable::unfocus;
use iced::widget::operation;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message as AppMessage, events::Shortcut, focus::KeyInput};
use crate::features::command_log::NoteKind;
use crate::features::new_session;
use crate::features::settings_view::AgentTab;
use crate::features::settings_view::roles::{Message, NAME_ID, Output, Pick, TEXT_ID};
use crate::nav::Key;

impl App {
    /// Opens Settings where the window's button for it leads: at the
    /// roles, or at the connections while there is no agent to give one to.
    pub(super) fn manage_roles(&mut self) -> Task<AppMessage> {
        let agents = self.session_agents();
        let mut missing = agents.iter().map(|a| a.unavailable);
        if missing.all(|why| why.is_some_and(|why| why != new_session::CHECKING)) {
            return self.connect_agents();
        }
        let open = self.open_agent_settings(AgentTab::Roles);
        self.settings_page.roles.in_list = self.settings_open;
        open
    }

    pub(super) fn on_role_setting(&mut self, message: Message) -> Task<AppMessage> {
        let before = self.settings_page.roles.picked_row();
        let output = self.settings_page.roles.update(message);
        let done = output.map_or_else(Task::none, |output| self.on_role_output(output));
        let roles = &self.settings_page.roles;
        if roles.picked_row() == before {
            return done;
        }
        Task::batch([done, roles.reveal_picked()])
    }

    fn on_role_output(&mut self, output: Output) -> Task<AppMessage> {
        match output {
            Output::Focus { id, all: false } => operation::focus(id),
            Output::Focus { id, all: true } => {
                Task::batch([operation::focus(id), operation::select_all(id)])
            }
            Output::Save {
                id,
                name,
                instructions,
            } => {
                let saved: Role = self.save_role(id.as_deref(), &name, &instructions);
                let roles = self.roles();
                self.settings_page.roles.saved(&saved, roles);
                self.flash(NoteKind::Info, format!("saved the role {}", saved.name));
                Task::none()
            }
            Output::AskDiscard { pick, name } => {
                let what = match pick {
                    Pick::Kept(_) => format!("Your changes to the role {name} are not saved."),
                    Pick::New(_) => format!("The new role {name} is not saved."),
                };
                self.confirm(Confirm::delete(
                    "Discard edits",
                    vec![what],
                    "Discard",
                    Purpose::DiscardRole(pick),
                ))
            }
            Output::AskDelete { id, name } => {
                let mut body = vec![
                    format!("Delete the role {name}?"),
                    "Sessions started with it go on without it where their agent allows that."
                        .into(),
                ];
                if role::is_sample(&id) {
                    body.push("It is one of gf's samples, and does not come back.".into());
                }
                self.confirm(Confirm::delete(
                    "Delete role",
                    body,
                    "Delete",
                    Purpose::DeleteRole(id),
                ))
            }
        }
    }

    /// Deletes a role, and takes it out of Codex's folder.
    pub(super) fn forget_role(&mut self, id: String) -> Task<AppMessage> {
        self.delete_role(&id);
        let roles = self.roles();
        self.settings_page.roles.deleted(&id, roles);
        let Some(codex) = self.role_folders().codex else {
            return Task::none();
        };
        Task::future(async move {
            let forgot = tokio::task::spawn_blocking(move || role::forget(&codex, &id)).await;
            if let Ok(Err(error)) = forgot {
                tracing::warn!(%error, "a deleted role's Codex profile stays");
            }
        })
        .discard()
    }

    /// Settings closed over edits: they are kept, which is not to be seen
    /// any more.
    pub(super) fn tell_unsaved_roles(&mut self) {
        let unsaved: Vec<_> = self.settings_page.roles.unsaved().collect();
        if unsaved.is_empty() {
            return;
        }
        let text = format!(
            "not saved yet, kept in Settings → AGENTS → Roles: {}",
            unsaved.join(", ")
        );
        self.flash(NoteKind::Info, text);
    }

    /// A key while the roles are shown; `None` leaves it to Settings.
    pub(super) fn role_settings_key(&mut self, k: &KeyInput) -> Option<Task<AppMessage>> {
        let field = self.pointer.field_at_key();
        let (in_name, in_text) = (field.is(NAME_ID), field.is(TEXT_ID));
        let typing = in_name || in_text;
        match k.shortcut {
            // The input method's own.
            Some(Shortcut::Escape) if typing && self.composing => return Some(Task::none()),
            Some(Shortcut::Escape) if typing => {
                self.settings_page.roles.in_list = true;
                return Some(operate(unfocus()));
            }
            Some(Shortcut::Save | Shortcut::Commit) => {
                return Some(self.on_role_setting(Message::Save));
            }
            Some(Shortcut::New) => return Some(self.on_role_setting(Message::New)),
            Some(s @ (Shortcut::Undo | Shortcut::Redo)) => {
                if in_name {
                    self.settings_page.roles.undo_name(s == Shortcut::Redo);
                }
                return Some(Task::none());
            }
            _ => {}
        }
        let nav = k.nav?;
        let roles = &mut self.settings_page.roles;
        if nav.key == Key::Tab {
            // The list, the name, the instructions, and around.
            let to = match (in_name, in_text) {
                _ if !roles.editable() => None,
                (true, _) => (!nav.shift).then_some(TEXT_ID),
                (_, true) => nav.shift.then_some(NAME_ID),
                _ => Some(if nav.shift { TEXT_ID } else { NAME_ID }),
            };
            roles.in_list = to.is_none();
            return Some(to.map_or_else(|| operate(unfocus()), operation::focus));
        }
        if typing {
            return Some(Task::none());
        }
        if !roles.in_list {
            return match nav.key {
                Key::Right | Key::Enter => {
                    roles.in_list = true;
                    Some(Task::none())
                }
                Key::Left => Some(self.show_agent_tab(AgentTab::Connections)),
                _ => None,
            };
        }
        match nav.key {
            Key::Up | Key::Down => {
                roles.step(nav.key == Key::Up);
                return Some(roles.reveal_picked());
            }
            Key::Left => roles.in_list = false,
            Key::Right | Key::Enter if roles.editable() => {
                roles.in_list = false;
                return Some(operation::focus(NAME_ID));
            }
            Key::Char('n') => return Some(self.on_role_setting(Message::New)),
            Key::Char('d') => return Some(self.on_role_setting(Message::Delete)),
            _ => {}
        }
        Some(Task::none())
    }
}
