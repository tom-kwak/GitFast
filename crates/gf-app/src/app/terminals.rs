//! The terminal cards of the active tab: another shell, showing one, and
//! closing one (asking first while a program runs in it).

use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};
use crate::features::terminal::{self, Job};

impl App {
    pub(super) fn on_terminal_card(&mut self, m: terminal::Message) -> Task<Message> {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.flash(NoteKind::Info, "open a repository to start its terminal");
            return Task::none();
        };
        self.typing = false;
        let launch = terminal::Launch {
            directory: tab.repo.cwd(),
            tokens: &self.tokens,
            scrollback: self.settings.terminal.scrollback_lines(),
            option_as_meta: self.settings.terminal.option_as_meta,
        };
        match m {
            terminal::Message::New => tab.terminal.spawn(&launch),
            terminal::Message::Select(id) => tab.terminal.select(id),
            terminal::Message::ToggleCards => {
                tab.terminal.toggle_cards();
                tab.terminal.focus()
            }
            terminal::Message::Reopen(id) => tab.terminal.reopen(id, &launch),
            terminal::Message::Menu => {
                // A program that takes the mouse (vim, htop) gets the click.
                let Some(id) = tab
                    .terminal
                    .id()
                    .filter(|_| !tab.terminal.mouse_reporting())
                else {
                    return Task::none();
                };
                let copy = tab.terminal.selection(id).is_some();
                self.menu_from_terminal = true;
                self.open_menu(terminal_menu(id, copy))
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
            terminal::Message::Close(id) => {
                let Some(session) = tab.terminal.session(id) else {
                    return Task::none();
                };
                let Job::Running(program) = session.job() else {
                    return self.close_terminal(id);
                };
                let program = program.map_or_else(|| "A program".to_owned(), |p| format!("`{p}`"));
                let body = vec![
                    format!(
                        "{program} is still running in {}.",
                        terminal::short_title(&session.title(), 40)
                    ),
                    "Closing the terminal stops it.".to_owned(),
                ];
                self.confirm(Confirm::delete(
                    "Close terminal",
                    body,
                    "Close",
                    Purpose::CloseTerminal(id),
                ))
            }
        }
    }

    /// Closes the terminal card `id` in whichever tab has it; back to gf's
    /// prompt when it was the active tab's last.
    pub(super) fn close_terminal(&mut self, id: u64) -> Task<Message> {
        let Some(i) = self.tabs.iter().position(|t| t.terminal.owns(id)) else {
            return Task::none();
        };
        let left = self.tabs[i].terminal.close(id);
        match (i == self.active, left) {
            (true, true) => self.tabs[i].terminal.focus(),
            (true, false) => self.focus_prompt(),
            (false, _) => Task::none(),
        }
    }
}

/// The shell's right-click menu; Copy only with text selected.
fn terminal_menu(id: u64, copy: bool) -> Menu<Message> {
    let m = |m| Message::Terminals(m);
    let mut entries = Vec::new();
    if copy {
        entries.push(Entry::item(
            'c',
            "Copy",
            "⌘C · the selected text",
            m(terminal::Message::Copy(id)),
        ));
    }
    entries.push(Entry::item(
        'p',
        "Paste",
        "⌘V · the clipboard into the shell",
        m(terminal::Message::Paste(id)),
    ));
    entries.push(Entry::Separator);
    entries.push(Entry::item(
        'k',
        "Clear",
        "⌘K · the scrollback and the screen",
        m(terminal::Message::Clear(id)),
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
                Entry::Separator => None,
            })
            .collect()
    }

    #[test]
    fn the_shell_menu_offers_copy_only_with_a_selection() {
        assert_eq!(labels(&terminal_menu(1, true)), ["Copy", "Paste", "Clear"]);
        assert_eq!(labels(&terminal_menu(1, false)), ["Paste", "Clear"]);
    }
}
