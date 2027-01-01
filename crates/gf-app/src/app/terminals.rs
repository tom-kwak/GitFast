//! The terminal cards of the active tab: another shell, showing one, and
//! closing one (asking first while a program runs in it).

use std::path::Path;
use std::time::Duration;

use gf_agent::role::Prepared;
use gf_core::model::RepoId;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message, Shortcut, focus::KeyInput};
use crate::app_state::Layout;
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};
use crate::features::find_in_files::Toggle;
use crate::features::terminal::{self, Job};
use crate::nav::Key;
use crate::platform::keys;
use crate::widgets::pointer::Field;

/// How long a shell's program sees a line less before its size comes back
/// (Redraw): long enough for it to take the first change.
const REDRAW_PAUSE: Duration = Duration::from_millis(100);

/// How a shell of `repo`'s tab starts. `socket`: where the hooks of agents
/// reach gf. `paths`: where gf keeps what its shells read.
pub(super) fn launch<'a>(
    repo: &'a gf_git::Repository,
    tokens: &'a crate::theme::Tokens,
    settings: &gf_config::Settings,
    layout: &Layout,
    socket: Option<&'a std::path::Path>,
    paths: &'a gf_config::AppPaths,
) -> terminal::Launch<'a> {
    terminal::Launch {
        directory: repo.cwd(),
        tokens,
        scrollback: settings.terminal.scrollback_lines(),
        option_as_meta: settings.terminal.option_as_meta,
        agent_socket: socket,
        shell_files: (settings.terminal.shell_integration).then(|| paths.data_dir()),
        narrow_list: layout.terminal_list_narrow,
        in_tab: layout.terminal_in_tab,
    }
}

impl App {
    /// Opens or reuses a shell and gives it keyboard focus.
    pub(super) fn open_terminal(&mut self) -> Task<Message> {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return Task::none();
        };
        self.typing = false;
        self.terminal_focused = true;
        let socket = self
            .agent_socket_ready
            .then_some(self.agent_socket.as_path());
        tab.terminal.open(&launch(
            &tab.repo,
            &self.tokens,
            &self.settings,
            &self.state.layout,
            socket,
            &self.paths,
        ))
    }

    /// What is typed to run the program of `provider`.
    pub(super) fn agent_program(&self, provider: &gf_agent::Provider) -> Option<String> {
        // Tests run something else in its place.
        #[cfg(test)]
        if let Some(stand_in) = &self.agent_starts.stand_in {
            return Some(stand_in.clone());
        }
        provider.programs.first().map(|p| (*p).to_owned())
    }

    /// What is typed to continue `session` of `provider`.
    pub(super) fn resume_program(
        &self,
        provider: &gf_agent::Provider,
        session: &str,
    ) -> Option<String> {
        #[cfg(test)]
        if let Some(stand_in) = &self.agent_starts.stand_in {
            return Some(stand_in.clone());
        }
        provider.resume_line(session)
    }

    /// Starts the agent `key` in a new shell of the active tab.
    fn run_agent(&mut self, key: &'static str, role: Option<&Prepared>) -> Task<Message> {
        let Some(provider) = gf_agent::provider::find(key) else {
            return Task::none();
        };
        let Some(program) = self.agent_program(provider) else {
            return Task::none();
        };
        let (line, role) = match role {
            Some(prepared) => self.role_line(provider, &program, prepared),
            None => (program, None),
        };
        if !self.tabs.is_empty() {
            self.state.use_agent(key);
        }
        self.in_new_shell(role, |terminal, launch| {
            terminal.spawn_running(launch, &line)
        })
    }

    /// Continues `session` of the agent `key` in a new shell of the active
    /// tab, in the folder it ran in.
    fn resume_agent(
        &mut self,
        key: &'static str,
        session: String,
        cwd: &Path,
        role: Option<&Prepared>,
    ) -> Task<Message> {
        let Some(provider) = gf_agent::provider::find(key) else {
            return Task::none();
        };
        let Some(line) = self.resume_program(provider, &session) else {
            return Task::none();
        };
        let (line, role) = match role {
            Some(prepared) => self.role_line(provider, &line, prepared),
            None => (line, None),
        };
        self.in_new_shell(role, |terminal, launch| {
            terminal.spawn_resuming(launch, (key, session), cwd, &line)
        })
    }

    /// Opens a shell for an agent in the active tab with `start`, remembering
    /// the `role` it has.
    fn in_new_shell(
        &mut self,
        role: Option<terminal::Role>,
        start: impl FnOnce(&mut terminal::State, &terminal::Launch<'_>) -> Task<Message>,
    ) -> Task<Message> {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.flash(NoteKind::Info, "open a repository to start its terminal");
            return Task::none();
        };
        self.typing = false;
        self.terminal_focused = true;
        let socket = self
            .agent_socket_ready
            .then_some(self.agent_socket.as_path());
        let launch = launch(
            &tab.repo,
            &self.tokens,
            &self.settings,
            &self.state.layout,
            socket,
            &self.paths,
        );
        if let Some(role) = role {
            tab.terminal.give_role(role);
        }
        start(&mut tab.terminal, &launch)
    }

    pub(super) fn on_terminal_card(&mut self, m: terminal::Message) -> Task<Message> {
        match m {
            terminal::Message::ToggleList => {
                let narrow = &mut self.state.layout.terminal_list_narrow;
                *narrow = !*narrow;
                return self
                    .active_tab()
                    .map_or_else(Task::none, |tab| tab.terminal.restore_focus());
            }
            terminal::Message::ShowAgent(id) => return self.show_agent_shell(id),
            terminal::Message::ListMenu(id) => return self.shell_list_menu(id),
            terminal::Message::Agent(key) => return self.run_agent(key, None),
            terminal::Message::AgentAs { key, role } => return self.run_agent(key, Some(&role)),
            terminal::Message::Resume {
                key,
                session,
                cwd,
                role,
            } => return self.resume_agent(key, session, &cwd, role.as_deref()),
            _ => {}
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.flash(NoteKind::Info, "open a repository to start its terminal");
            return Task::none();
        };
        self.typing = false;
        let socket = self
            .agent_socket_ready
            .then_some(self.agent_socket.as_path());
        let launch = launch(
            &tab.repo,
            &self.tokens,
            &self.settings,
            &self.state.layout,
            socket,
            &self.paths,
        );
        match m {
            terminal::Message::Move => {
                let moved = tab.terminal.move_placement();
                self.terminal_focused = tab.terminal.visible();
                let focus = tab.terminal.restore_focus();
                if let Some(in_tab) = moved {
                    self.set_terminal_mode(in_tab);
                }
                focus
            }
            terminal::Message::New => {
                self.terminal_focused = true;
                tab.terminal.spawn(&launch)
            }
            terminal::Message::Split(id) => {
                self.terminal_focused = true;
                tab.terminal.split(id, &launch)
            }
            terminal::Message::Divide(id, drag) => {
                tab.terminal.divide(id, drag, &self.tokens);
                Task::none()
            }
            // Done above, before the tab is borrowed.
            terminal::Message::Agent(_)
            | terminal::Message::AgentAs { .. }
            | terminal::Message::Resume { .. }
            | terminal::Message::ShowAgent(_)
            | terminal::Message::ToggleList
            | terminal::Message::ListMenu(_) => Task::none(),
            terminal::Message::Select(id) => tab.terminal.select(id),
            terminal::Message::Menu(id) => {
                // A program that takes the mouse (vim, htop) gets the click.
                if !tab.terminal.owns(id) || tab.terminal.mouse_reporting(id) {
                    return Task::none();
                }
                // The menu acts on the shell clicked: it takes the keyboard.
                let select = tab.terminal.select(id);
                let copy = tab.terminal.selection(id).is_some();
                self.menu_from_terminal = true;
                Task::batch([select, self.open_menu(terminal_menu(id, copy))])
            }
            terminal::Message::Copy(id) => {
                let copied = tab.terminal.selection(id).map(iced::clipboard::write);
                let focus = tab.terminal.focus();
                Task::batch(copied.into_iter().chain([focus]))
            }
            terminal::Message::Paste(id) => {
                let paste = iced::clipboard::read().and_then(move |text| {
                    Task::done(Message::Terminal(iced_term::Event::BackendCall(
                        id,
                        iced_term::BackendCommand::Paste(text),
                    )))
                });
                Task::batch([paste, tab.terminal.focus()])
            }
            terminal::Message::Clear(id) => {
                tab.terminal.update(id, iced_term::BackendCommand::Clear);
                tab.terminal.focus()
            }
            terminal::Message::Find(id, m) => tab.terminal.find(id, m, &self.tokens),
            terminal::Message::Redraw(id) => {
                tab.terminal
                    .update(id, iced_term::BackendCommand::RedrawStart);
                // The program must see the shorter screen before its own
                // size comes back, or it sees no change and keeps its screen.
                let end = Task::perform(tokio::time::sleep(REDRAW_PAUSE), move |()| {
                    Message::Terminal(iced_term::Event::BackendCall(
                        id,
                        iced_term::BackendCommand::RedrawEnd,
                    ))
                });
                Task::batch([end, tab.terminal.focus()])
            }
            terminal::Message::Close(id) => {
                let Some(session) = tab.terminal.session(id) else {
                    return Task::none();
                };
                let status = match session.current_job() {
                    Job::Idle => return self.close_terminal(id),
                    Job::Running(Some(program)) => {
                        format!("`{program}` is still running in this terminal.")
                    }
                    Job::Running(None) => "A program is still running in this terminal.".to_owned(),
                    Job::Alive => "This terminal may still be running a program.".to_owned(),
                };
                let body = vec![status, "Closing the terminal stops it.".to_owned()];
                self.confirm(Confirm::delete(
                    "Close terminal",
                    body,
                    "Close",
                    Purpose::CloseTerminal(id),
                ))
            }
        }
    }

    /// Works out, off the UI thread, where shells that changed folder are
    /// against their tab's repository.
    /// Keeps the terminal where the user last moved it, in every tab: the
    /// active tab moved already, the others follow, and new terminals open
    /// there (`Layout::terminal_in_tab`).
    fn set_terminal_mode(&mut self, in_tab: bool) {
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                tab.terminal.set_mode(in_tab);
            }
        }
        self.state.layout.terminal_in_tab = in_tab;
    }

    pub(super) fn locate_shells(&mut self) -> Task<Message> {
        Task::batch(
            self.tabs
                .iter_mut()
                .flat_map(|tab| tab.terminal.unlocated())
                .map(|(id, root, cwd)| {
                    let at = cwd.clone();
                    Task::perform(
                        tokio::task::spawn_blocking(move || terminal::locate(&root, &cwd)),
                        // A panicked task leaves that folder unsaid.
                        move |place| Message::ShellLocated(id, at, place.ok()),
                    )
                }),
        )
    }

    /// After each message: the shell on screen gets its output every
    /// frame, the others twice a second (see `terminal::pace`).
    pub(super) fn pace_shells(&self) {
        for (i, tab) in self.tabs.iter().enumerate() {
            tab.terminal.pace(i == self.active);
        }
    }

    /// Handles a key of a shell's find bar, pressed in the bar or in the
    /// shell; `None` for any other key.
    pub(super) fn terminal_find_key(&mut self, k: &KeyInput) -> Option<Task<Message>> {
        use terminal::find::Message as Find;
        if !self.terminal_accepts_input() {
            return None;
        }
        let shells = &self.active_tab()?.terminal;
        let field = self.pointer.field_at_key();
        let (id, in_bar) = match &field {
            Field::Named(widget) => match shells.find_field(widget) {
                Some(id) => (id, true),
                None if shells.shows_widget(widget) => (shells.id()?, false),
                None => return None,
            },
            // A press on the panel's header leaves no widget focused.
            Field::None if self.terminal_has_focus() => (shells.id()?, false),
            _ => return None,
        };
        let find = if keys::opens_terminal_find(k.chord, k.shortcut == Some(Shortcut::FindInFile)) {
            Find::Open
        } else if !shells.finding(id) {
            return None;
        } else {
            // The input method's own ⏎ / Esc while composing.
            if shells.composing
                && (k.nav.is_some_and(|nav| nav.key == Key::Enter)
                    || k.shortcut == Some(Shortcut::Escape))
            {
                return Some(Task::none());
            }
            match k.shortcut {
                Some(Shortcut::Escape) => Find::Close,
                Some(Shortcut::FindMatch { back })
                    if in_bar || keys::moves_terminal_match(k.chord) =>
                {
                    Find::Move { older: back }
                }
                _ if !in_bar => return None,
                Some(Shortcut::FindInFile) => Find::Open,
                _ => match (k.nav, k.chord) {
                    (Some(nav), _) if nav.key == Key::Enter => Find::Move { older: !nav.shift },
                    (_, Some(chord)) if chord.alt && !chord.shift => {
                        Find::Toggle(Toggle::of_key(chord.key)?)
                    }
                    _ => return None,
                },
            }
        };
        Some(self.on_terminal_card(terminal::Message::Find(id, find)))
    }

    /// Closes the terminal card `id` in whichever tab has it; back to the
    /// panel before it when it was the active tab's last.
    pub(super) fn close_terminal(&mut self, id: u64) -> Task<Message> {
        let Some(i) = self.tabs.iter().position(|t| t.terminal.owns(id)) else {
            return Task::none();
        };
        let left = self.tabs[i].terminal.close(id);
        match (i == self.active, left) {
            (true, true) => self.tabs[i].terminal.restore_focus(),
            (true, false) => self.hide_terminal(),
            (false, _) => Task::none(),
        }
    }
}

impl App {
    /// The `×` of the TERMINAL tab: closes all its shells, asking first
    /// while a program runs in one.
    pub(super) fn ask_close_shells(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.id();
        let running = tab.terminal.running();
        let status = if !running.is_empty() {
            format!("Still running: {}", running.join(", "))
        } else if tab.terminal.may_be_running() {
            "These terminals may still be running a program.".to_owned()
        } else {
            return self.close_shells(repo);
        };
        let body = vec![status, "Closing the terminals stops it.".to_owned()];
        self.confirm(Confirm::delete(
            "Close terminals",
            body,
            "Close",
            Purpose::CloseTerminals(repo),
        ))
    }

    pub(super) fn close_shells(&mut self, repo: RepoId) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == repo);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.repo.id() == repo) else {
            return Task::none();
        };
        let shown = tab.terminal.visible();
        tab.terminal.close_all();
        if active && shown {
            self.hide_terminal()
        } else {
            Task::none()
        }
    }

    /// The menu of shell `id`'s line in the list.
    fn shell_list_menu(&mut self, id: u64) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let Some(session) = tab.terminal.session(id) else {
            return Task::none();
        };
        let menu = shell_list_menu(id, session.name(), tab.terminal.id() == Some(id));
        self.open_menu(menu)
    }
}

/// A shell's menu in the list; `shown`: it is the shell on screen, which
/// the shell keys and redrawing act on.
fn shell_list_menu(id: u64, name: String, shown: bool) -> Menu<Message> {
    let m = |m| Message::Terminals(m);
    let mut entries = Vec::new();
    if !shown {
        entries.push(Entry::item(
            'o',
            "show",
            "show this terminal",
            m(terminal::Message::Select(id)),
        ));
    }
    let clear = Entry::item(
        'k',
        "clear",
        "the scrollback and the screen",
        m(terminal::Message::Clear(id)),
    );
    if shown {
        entries.push(clear.shortcut(keys::TERMINAL_CLEAR));
        entries.push(Entry::item(
            'r',
            "redraw",
            "the program repaints its screen at this size",
            m(terminal::Message::Redraw(id)),
        ));
    } else {
        entries.push(clear);
    }
    entries.push(Entry::Separator);
    entries.push(Entry::caution(
        'w',
        "close",
        "close this terminal; stops what runs in it",
        m(terminal::Message::Close(id)),
    ));
    Menu {
        title: name,
        entries,
    }
}

/// The shell's right-click menu; copy only with text selected.
fn terminal_menu(id: u64, copy: bool) -> Menu<Message> {
    let m = |m| Message::Terminals(m);
    let mut entries = Vec::new();
    if copy {
        entries.push(
            Entry::item(
                'c',
                "copy",
                "the selected text",
                m(terminal::Message::Copy(id)),
            )
            .shortcut(keys::TERMINAL_COPY),
        );
    }
    entries.push(
        Entry::item(
            'p',
            "paste",
            "the clipboard into the shell",
            m(terminal::Message::Paste(id)),
        )
        .shortcut(keys::TERMINAL_PASTE),
    );
    entries.push(
        Entry::item(
            'f',
            "find",
            "text in the screen and the scrollback",
            m(terminal::Message::Find(id, terminal::find::Message::Open)),
        )
        .shortcut(keys::TERMINAL_FIND),
    );
    entries.push(Entry::Separator);
    entries.push(
        Entry::item(
            's',
            "split",
            "another terminal beside this one, in its folder",
            m(terminal::Message::Split(id)),
        )
        .shortcut(keys::TERMINAL_SPLIT),
    );
    entries.push(Entry::Separator);
    entries.push(
        Entry::item(
            'k',
            "clear",
            "the scrollback and the screen",
            m(terminal::Message::Clear(id)),
        )
        .shortcut(keys::TERMINAL_CLEAR),
    );
    entries.push(Entry::item(
        'r',
        "redraw",
        "the program repaints its screen at this size",
        m(terminal::Message::Redraw(id)),
    ));
    Menu {
        title: "Terminal".to_owned(),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::context_menu::Entry;

    fn labels(menu: &Menu<Message>) -> Vec<&str> {
        menu.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { label, .. } => Some(label.as_str()),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_listed_shells_menu_shows_it_or_acts_on_it_and_closes_it_last() {
        let keys = |menu: &Menu<Message>| -> String {
            menu.entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Item { key, .. } => Some(*key),
                    Entry::Separator | Entry::Heading(_) => None,
                })
                .collect()
        };
        let shown = shell_list_menu(1, "zsh".into(), true);
        assert_eq!(keys(&shown), "krw");
        assert!(shown.caution_last());
        // A hidden shell can be shown; redraw is for the one on screen.
        let hidden = shell_list_menu(2, "zsh".into(), false);
        assert_eq!(keys(&hidden), "okw");
        assert!(matches!(
            hidden.entries.first(),
            Some(Entry::Item {
                on: Message::Terminals(terminal::Message::Select(2)),
                ..
            })
        ));
    }

    #[test]
    fn the_shell_menu_offers_copy_only_with_a_selection() {
        assert_eq!(
            labels(&terminal_menu(1, true)),
            ["copy", "paste", "find", "split", "clear", "redraw"]
        );
        assert_eq!(
            labels(&terminal_menu(1, false)),
            ["paste", "find", "split", "clear", "redraw"]
        );
    }
}
