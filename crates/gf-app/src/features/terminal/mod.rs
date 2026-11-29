//! One lazily opened PTY for each repository tab.

mod input;
mod scrollbar;

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use iced::{Element, Subscription, Task};
use iced_term::settings::{BackendSettings, FontSettings, Settings, ThemeSettings};
use iced_term::{ColorPalette, Command, Event, Terminal, TerminalView, actions::Action};

use crate::{platform, theme::Tokens};

#[derive(Default)]
pub struct State {
    pub visible: bool,
    dirty: bool,
    session: Option<Terminal>,
    pub status: Option<String>,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal").field("id", &self.id()).finish()
    }
}

impl State {
    pub fn open(&mut self, directory: &Path, tokens: &Tokens) -> Task<crate::app::Message> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.visible = true;
        if self.session.is_none() {
            let settings = Settings {
                backend: BackendSettings {
                    program: platform::terminal_shell(),
                    working_directory: Some(directory.to_owned()),
                    env: [
                        ("TERM".into(), "xterm-256color".into()),
                        (
                            "PATH".into(),
                            gf_core::tool_path::tool_path()
                                .to_string_lossy()
                                .into_owned(),
                        ),
                    ]
                    .into(),
                    ..BackendSettings::default()
                },
                font: font(tokens),
                theme: ThemeSettings::new(Box::new(palette(tokens))),
            };
            match Terminal::new(NEXT.fetch_add(1, Ordering::Relaxed), settings) {
                Ok(session) => {
                    self.session = Some(session);
                    self.status = None;
                }
                Err(error) => self.status = Some(format!("Could not open shell: {error}")),
            }
        }
        self.focus()
    }

    pub fn focus(&self) -> Task<crate::app::Message> {
        self.session
            .as_ref()
            .filter(|_| self.visible)
            .map_or_else(Task::none, |s| TerminalView::focus(s.widget_id().clone()))
    }

    pub fn widget_id(&self) -> Option<&iced::widget::Id> {
        self.session.as_ref().map(Terminal::widget_id)
    }

    pub fn id(&self) -> Option<u64> {
        self.session.as_ref().map(|s| s.id)
    }

    /// The shell, with its scroll position on the right once it has history.
    pub fn view(&self, interactive: bool, t: &Tokens) -> Option<Element<'_, Event>> {
        self.session.as_ref().map(|s| {
            iced::widget::row![
                input::view(s, interactive),
                scrollbar::view(s.id, s.scroll_position(), t.dim)
            ]
            .into()
        })
    }

    pub fn subscription(&self) -> Option<Subscription<Event>> {
        self.session.as_ref().map(Terminal::subscription)
    }

    pub fn needs_paint(&self) -> bool {
        self.visible && self.dirty && self.session.is_some()
    }

    pub fn paint(&mut self) {
        if std::mem::take(&mut self.dirty)
            && let Some(s) = &mut self.session
        {
            s.handle(Command::ProxyToBackend(
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup),
            ));
        }
    }

    pub fn update(&mut self, cmd: iced_term::BackendCommand) {
        use iced_term::{AlacrittyEvent, BackendCommand};
        match &cmd {
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Wakeup) => {
                self.dirty = true;
                return;
            }
            BackendCommand::ProcessAlacrittyEvent(
                AlacrittyEvent::Exit | AlacrittyEvent::PtyWrite(_),
            ) => {}
            BackendCommand::ProcessAlacrittyEvent(_) => return,
            // Only route terminal input and output; gf owns external navigation.
            BackendCommand::ProcessLink(_, _) => return,
            _ => {}
        }

        if let Some(s) = &mut self.session
            && s.handle(Command::ProxyToBackend(cmd)) == Action::Shutdown
        {
            self.session = None;
            self.status = Some("Shell exited".into());
        }
    }

    pub fn restyle(&mut self, t: &Tokens) {
        if let Some(s) = &mut self.session {
            s.handle(Command::ChangeTheme(Box::new(palette(t))));
            s.handle(Command::ChangeFont(font(t)));
        }
    }
}

fn font(t: &Tokens) -> FontSettings {
    FontSettings {
        size: t.font_size,
        font_type: platform::mono_font(),
        ..FontSettings::default()
    }
}

fn palette(t: &Tokens) -> ColorPalette {
    let hex = |color: iced::Color| {
        let [r, g, b, _] = color.into_rgba8();
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let a = t.ansi;
    ColorPalette {
        foreground: hex(t.fg),
        background: hex(t.bg),
        bright_foreground: Some(hex(t.fg)),
        dim_foreground: hex(t.dim),
        black: hex(a.black),
        bright_black: hex(t.dim),
        dim_black: hex(a.black),
        red: hex(a.red),
        bright_red: hex(a.red),
        dim_red: hex(a.red),
        green: hex(a.green),
        bright_green: hex(a.green),
        dim_green: hex(a.green),
        yellow: hex(a.yellow),
        bright_yellow: hex(a.yellow),
        dim_yellow: hex(a.yellow),
        blue: hex(a.blue),
        bright_blue: hex(a.blue),
        dim_blue: hex(a.blue),
        magenta: hex(a.magenta),
        bright_magenta: hex(a.magenta),
        dim_magenta: hex(a.magenta),
        cyan: hex(a.cyan),
        bright_cyan: hex(a.cyan),
        dim_cyan: hex(a.cyan),
        white: hex(a.white),
        bright_white: hex(a.white),
        dim_white: hex(a.white),
    }
}
