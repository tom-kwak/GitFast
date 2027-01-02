//! The app's menus: what they depend on, opening those in the window, and
//! running what was chosen (`features/menu_bar`, `platform::menu`).

use iced::Task;
use iced::futures::{SinkExt, Stream};

use super::focus::KeyInput;
use super::{App, Message, Shortcut};
use crate::features::context_menu;
use crate::features::menu_bar::{self, Command, State, TITLES};
use crate::features::{terminal, welcome};
use crate::platform;

impl App {
    pub(super) fn menu_state(&self) -> State {
        let tab = self.active_tab();
        State {
            free: self.terminal_accepts_input(),
            settings_open: self.settings_open && self.dialog.is_none(),
            repo: tab.is_some(),
            undo: tab.is_some_and(|tab| tab.undo.next(false).is_some()),
            redo: tab.is_some_and(|tab| tab.undo.next(true).is_some()),
        }
    }

    /// Puts the menus in the system's menu bar, if it has one.
    pub(super) fn install_menu_bar(&mut self) {
        let state = self.menu_state();
        self.system_menus = platform::menu::install(&state).then(|| (state, self.keymap.clone()));
    }

    /// Runs after every message: the system's menus are touched only when
    /// something they show has changed.
    pub(super) fn sync_menu_bar(&mut self) {
        if self.system_menus.is_none() {
            return;
        }
        let state = self.menu_state();
        let shown = self.system_menus.as_ref();
        if shown.is_some_and(|(was, keys)| *was == state && *keys == self.keymap) {
            return;
        }
        platform::menu::update(&state);
        self.system_menus = Some((state, self.keymap.clone()));
    }

    pub(super) fn on_menu_bar(&mut self, m: menu_bar::Message) -> Task<Message> {
        let open = self.menu.as_ref().and_then(context_menu::State::bar);
        match m {
            menu_bar::Message::Press(i) if open == Some(i) => self.close_menu(),
            menu_bar::Message::Press(i) => {
                let task = self.open_bar_menu(i, false);
                self.menu_bar_mouse = Some((i, iced::Point::ORIGIN));
                task
            }
            menu_bar::Message::Over(i, at) => {
                let was = self.menu_bar_mouse.replace((i, at));
                let moved = was.is_some_and(|was| was != (i, at));
                if moved && open.is_some_and(|open| open != i) {
                    self.open_bar_menu(i, false)
                } else {
                    Task::none()
                }
            }
        }
    }

    /// Opens menu `i` of the window's menu bar, in place of another of
    /// them. Not over a dialog, nor where the system has the menus.
    pub(super) fn open_bar_menu(&mut self, i: usize, by_key: bool) -> Task<Message> {
        if !self.menus_in_window {
            return Task::none();
        }
        if self.menu.take_if(|menu| menu.bar().is_some()).is_none() {
            self.menu_bar_mouse = None;
        }
        let state = self.menu_state();
        if !state.free {
            return Task::none();
        }
        let Some(menu) = menu_bar::menus(&state, false).into_iter().nth(i) else {
            return Task::none();
        };
        let menu = self.name_editor_items(menu.drop_down(Message::MenuCommand));
        let at = menu_bar::anchor(&self.tokens, i);
        self.menu = Some(context_menu::State::of_bar(i, at, menu, by_key));
        self.menu_from_terminal = false;
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    /// ←/→ in a menu of the menu bar: the one beside it.
    pub(super) fn step_bar_menu(&mut self, open: usize, back: bool) -> Task<Message> {
        let n = TITLES.len();
        self.open_bar_menu((open + if back { n - 1 } else { 1 }) % n, true)
    }

    pub(super) fn on_menu_command(&mut self, command: Command) -> Task<Message> {
        // The item was on when it was chosen; a dialog may have come since.
        let state = self.menu_state();
        let anywhere = matches!(
            command,
            Command::Key(Shortcut::Quit | Shortcut::Settings) | Command::ReportIssue
        );
        if !state.free && !anywhere {
            return Task::none();
        }
        match command {
            Command::Field => Task::none(),
            // Goes to the find of what is on screen, as the keys do.
            Command::Key(s @ Shortcut::FindInFile) => {
                // The shell's own, which has other keys off macOS.
                if self.terminal_has_focus()
                    && let Some(id) = self.active_tab().and_then(|tab| tab.terminal.id())
                {
                    let open = terminal::Message::Find(id, terminal::find::Message::Open);
                    return self.on_terminal_card(open);
                }
                self.pointer.forget_field();
                self.on_key_input(KeyInput {
                    shortcut: Some(s),
                    menu: None,
                    nav: None,
                    chord: None,
                })
            }
            Command::Key(s) => self.on_shortcut(s),
            Command::Clone => self.clone_dialog(String::new()),
            Command::Reveal => self.active_tab().map_or_else(Task::none, |tab| {
                super::repo_tabs::reveal(tab.repo.cwd().to_path_buf())
            }),
            Command::ReportIssue => self.open_url(&format!("{}/issues/new", welcome::GITHUB_URL)),
        }
    }
}

/// What is chosen in the system's menu bar.
pub(super) fn system_choices() -> impl Stream<Item = Message> {
    iced::stream::channel(
        1,
        async |mut out: iced::futures::channel::mpsc::Sender<Message>| {
            loop {
                let command = platform::menu::chosen().await;
                let _ = out.send(Message::MenuCommand(command)).await;
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::super::keyboard_tests::{chord, press};
    use super::super::ui_sweep::{Fixture, Ui};
    use super::*;
    use crate::nav::Key;

    /// A window with its own menu bar, as off macOS.
    async fn with_menus() -> Ui {
        let mut ui = Ui::open().await;
        ui.app.menus_in_window = true;
        ui
    }

    fn open_menu(ui: &Ui) -> Option<&str> {
        let menu = ui.app.menu.as_ref()?;
        menu.bar().map(|_| menu.title())
    }

    #[tokio::test]
    async fn a_title_opens_its_menu_and_closes_it_again() {
        let mut ui = with_menus().await;
        let _ = ui.click("File").await;
        assert_eq!(open_menu(&ui), Some("File"));
        assert!(ui.shows("Clone repository…"));
        let _ = ui.click("File").await;
        assert_eq!(open_menu(&ui), None);
    }

    #[tokio::test]
    async fn an_open_menu_follows_the_mouse_and_the_arrows() {
        let mut ui = with_menus().await;
        // Nothing opens under a passing mouse.
        let over = |i, x| Message::MenuBar(menu_bar::Message::Over(i, iced::Point::new(x, 5.0)));
        let _ = ui.send(over(1, 5.0)).await;
        assert_eq!(open_menu(&ui), None);

        let _ = ui.click("File").await;
        let _ = ui.send(over(1, 5.0)).await;
        assert_eq!(open_menu(&ui), Some("Edit"));
        press(&mut ui, Key::Left).await;
        assert_eq!(open_menu(&ui), Some("File"));
        press(&mut ui, Key::Left).await;
        assert_eq!(open_menu(&ui), Some("Help"), "goes around");
        press(&mut ui, Key::Right).await;
        assert_eq!(open_menu(&ui), Some("File"));
        chord(&mut ui, Shortcut::Escape).await;
        assert_eq!(open_menu(&ui), None);
    }

    #[tokio::test]
    async fn a_mouse_at_rest_leaves_the_menu_a_key_opened() {
        let mut ui = with_menus().await;
        let over = |i, x| Message::MenuBar(menu_bar::Message::Over(i, iced::Point::new(x, 5.0)));
        let _ = ui.click("File").await;
        let _ = ui.send(over(0, 5.0)).await;
        chord(&mut ui, Shortcut::Escape).await;
        // The new titles report the mouse that has not moved since.
        chord(&mut ui, Shortcut::MenuBar(1)).await;
        let _ = ui.send(over(0, 5.0)).await;
        assert_eq!(open_menu(&ui), Some("Edit"));
        let _ = ui.send(over(0, 6.0)).await;
        assert_eq!(open_menu(&ui), Some("File"), "moved");
    }

    #[tokio::test]
    async fn a_menu_leaves_the_keyboard_with_the_shell() {
        let mut ui = with_menus().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(ui.app.terminal_has_focus());
        let _ = ui.click("File").await;
        assert_eq!(open_menu(&ui), Some("File"));
        assert!(!ui.app.terminal_has_focus(), "the menu has the keys");
        chord(&mut ui, Shortcut::Escape).await;
        assert!(ui.app.terminal_has_focus());

        let _ = ui.click("Edit").await;
        let _ = ui.click("Find…").await;
        let shells = &ui.app.active_tab().expect("a tab").terminal;
        assert!(shells.finding(shells.id().expect("a shell")));
        assert!(!ui.app.history_search_shown());
    }

    #[tokio::test]
    async fn the_tab_list_opens_under_the_tab_bar() {
        let mut ui = with_menus().await;
        let other = Fixture::new();
        let path = other.repo.path().to_path_buf();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        let _ = ui.send(Message::Key(Shortcut::TabList)).await;
        assert!(ui.app.tab_list.is_some());
        let y = |ui: &Ui| {
            let footer = ui
                .targets()
                .into_iter()
                .find(|t| t.label.contains(" close · "));
            footer.expect("the list").at.y
        };
        let with = y(&ui);
        ui.app.menus_in_window = false;
        let lower = with - y(&ui);
        assert!(
            (lower - menu_bar::height(&ui.app.tokens)).abs() < 1.0,
            "{lower}"
        );
    }

    #[tokio::test]
    async fn an_item_runs_what_the_rest_of_gf_does() {
        let mut ui = with_menus().await;
        let _ = ui.click("File").await;
        let _ = ui.click("Clone repository…").await;
        assert!(ui.app.menu.is_none());
        let title = ui.app.dialog.as_ref().expect("the dialog").title.clone();

        // The menus wait while the dialog is up.
        let _ = ui.send(Message::Key(Shortcut::MenuBar(0))).await;
        let _ = ui.send(Message::MenuBar(menu_bar::Message::Press(0))).await;
        assert_eq!(open_menu(&ui), None);
        let _ = ui
            .send(Message::MenuCommand(Command::Key(Shortcut::Open)))
            .await;
        assert!(ui.app.picker.is_none());
        assert_eq!(ui.app.dialog.as_ref().expect("the dialog").title, title);
    }

    #[tokio::test]
    async fn without_a_repository_its_items_are_off() {
        let mut ui = Ui::welcome().await;
        ui.app.menus_in_window = true;
        let _ = ui.click("File").await;
        // `x`: open in editor.
        let letter = KeyInput {
            shortcut: None,
            menu: Some(context_menu::Key::Char('x')),
            nav: None,
            chord: None,
        };
        let _ = ui.send(Message::KeyInput(letter)).await;
        assert_eq!(open_menu(&ui), Some("File"), "nothing was chosen");
        // The menu's item, not the page's button of the same name.
        let item = (ui.targets().into_iter())
            .filter(|t| t.label == "Clone repository…")
            .min_by(|a, b| a.at.y.total_cmp(&b.at.y))
            .expect("the menu's item");
        let _ = ui.click_at(&item, iced::mouse::Button::Left).await;
        assert!(ui.app.dialog.is_some());
    }

    /// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_the_menu_bar`
    #[tokio::test]
    #[ignore = "draws pictures"]
    async fn shots_of_the_menu_bar() {
        let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot directory");
        let mut ui = with_menus().await;
        for theme in ["studio-light", "studio-dark", "modern-dark", "dark"] {
            ui.app.set_theme(theme);
            for (i, name) in [(0, "file"), (1, "edit"), (2, "help")] {
                let _ = ui.send(Message::Key(Shortcut::MenuBar(i))).await;
                ui.settle();
                ui.shoot(&dir, &format!("menu-{name}-{theme}"));
                let _ = ui.send(Message::Key(Shortcut::Escape)).await;
            }
        }
    }
}
