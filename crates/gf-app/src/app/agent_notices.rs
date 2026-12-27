//! Calling the user back to gf while its window is behind others: a banner
//! that says which agent wants what, or the Dock icon (taskbar button)
//! where there is no banner to show.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gf_config::AgentNotices;
use iced::Task;
use iced::futures::{SinkExt, Stream};
use iced::window::{self, UserAttention};

use super::{App, Message};
use crate::features::worktrees::AgentState;
use crate::platform::notify;
use crate::widgets::format::{capitalized, truncate};

/// A turn shorter than this ends without a banner: the user has hardly
/// looked away.
const LONG_TURN: Duration = Duration::from_secs(30);

/// Longest tool name in a banner (an MCP server names its own).
const TOOL_CHARS: usize = 40;

/// Why the user is called back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Call {
    /// The agent waits for an answer.
    Asks(gf_agent::Ask),
    /// Its turn is over, and took this long when gf saw it start.
    Done(Option<Duration>),
}

impl Call {
    /// What calls the user when an agent's state moves from `before` to
    /// `after`; other moves need nothing. `turn`: how long its turn has
    /// taken.
    pub(super) fn on(
        before: Option<&gf_agent::Activity>,
        after: Option<&gf_agent::Activity>,
        turn: Option<Duration>,
    ) -> Option<Self> {
        use gf_agent::Activity::{Asking, Waiting, Working};
        match (before, after?) {
            (Some(Asking(_)), Asking(_)) => None,
            (_, Asking(ask)) => Some(Self::Asks(ask.clone())),
            (Some(Working), Waiting) => Some(Self::Done(turn)),
            _ => None,
        }
    }

    /// Whether it gets a banner under the user's setting.
    fn has_banner(&self, setting: AgentNotices) -> bool {
        match self {
            Self::Asks(_) => setting != AgentNotices::Off,
            Self::Done(turn) => {
                setting == AgentNotices::AsksAndDone && turn.is_some_and(|t| t >= LONG_TURN)
            }
        }
    }

    /// The banner's text. It shows on a locked screen and stays in the
    /// system's center, so it never holds what the agent wrote: no command,
    /// no path, no question (docs/AI_INTEGRATION.md §4.3).
    fn text(&self) -> String {
        match self {
            Self::Asks(gf_agent::Ask::Tool(summary)) => {
                let tool = summary.split_whitespace().next().unwrap_or("a tool");
                // "a tool", when the agent did not name it.
                if tool == "a" {
                    "Wants to run a tool".to_owned()
                } else {
                    format!("Wants to run {}", truncate(tool, TOOL_CHARS))
                }
            }
            Self::Asks(gf_agent::Ask::Question(_)) => "Has a question for you".to_owned(),
            Self::Done(_) => "Finished its turn".to_owned(),
        }
    }

    /// Without a banner: insistently when the agent waits (the Dock icon
    /// bounces until gf is in front, Windows flashes the taskbar), else once.
    fn attention(&self) -> UserAttention {
        match self {
            Self::Asks(_) => UserAttention::Critical,
            Self::Done(_) => UserAttention::Informational,
        }
    }
}

/// A banner on screen or in the system's center.
#[derive(Debug)]
pub(super) struct Notice {
    number: u64,
    call: Call,
}

fn request_attention(kind: UserAttention) -> Task<Message> {
    window::latest().and_then(move |id| window::request_user_attention(id, Some(kind)))
}

impl App {
    /// Calls the user back for the agent in `shell`. Nothing while gf's
    /// window is in front: the card and the status line say it.
    pub(super) fn call_back(&mut self, shell: u64, agent: &str, call: Call) -> Task<Message> {
        if self.window_focused {
            return Task::none();
        }
        if !notify::AVAILABLE || !call.has_banner(self.settings.terminal.agent_notices) {
            return request_attention(call.attention());
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let agent = capitalized(agent);
        let banner = notify::Banner {
            shell,
            number,
            title: match self.agent_tree(shell) {
                Some(tree) => format!("{agent} · {tree}"),
                None => agent,
            },
            body: call.text(),
            sound: matches!(call, Call::Asks(_)),
        };
        // One banner per shell: the news replaces what it said before.
        if let Some(old) = self.agent_notices.insert(shell, Notice { number, call }) {
            notify::withdraw(shell, old.number);
        }
        Task::perform(notify::show(banner), move |shown| Message::NoticeShown {
            shell,
            number,
            shown,
        })
    }

    /// The system took a banner, or did not (not allowed, no app bundle).
    pub(super) fn on_notice_shown(
        &mut self,
        shell: u64,
        number: u64,
        shown: bool,
    ) -> Task<Message> {
        let current = self
            .agent_notices
            .get(&shell)
            .is_some_and(|notice| notice.number == number);
        if !current {
            // Answered or replaced before it was up.
            notify::withdraw(shell, number);
            return Task::none();
        }
        if shown {
            return Task::none();
        }
        match self.agent_notices.remove(&shell) {
            Some(notice) if !self.window_focused => request_attention(notice.call.attention()),
            _ => Task::none(),
        }
    }

    /// Takes back the banners that no longer hold: the agent got its
    /// answer, works again or is gone, or its finished turn was looked at.
    pub(super) fn settle_agent_notices(&mut self) {
        let (cards, focused) = (&self.agent_cards, self.window_focused);
        self.agent_notices.retain(|&shell, notice| {
            let state = cards.iter().find(|c| c.shell == shell).map(|c| c.state);
            let holds = match notice.call {
                Call::Asks(_) => state == Some(AgentState::Asking),
                // A shell on screen marks nothing done; it is seen once gf
                // is in front.
                Call::Done(_) => match state {
                    Some(AgentState::Done) => true,
                    Some(AgentState::Waiting) => !focused,
                    _ => false,
                },
            };
            if !holds {
                notify::withdraw(shell, notice.number);
            }
            holds
        });
    }

    /// A banner was clicked: brings gf to the front at its shell.
    pub(super) fn on_notice_clicked(&mut self, shell: u64) -> Task<Message> {
        if let Some(notice) = self.agent_notices.remove(&shell) {
            notify::withdraw(shell, notice.number);
        }
        let front = window::latest()
            .and_then(|id| Task::batch([window::minimize(id, false), window::gain_focus(id)]));
        // The settings would cover the shell.
        self.settings_open = false;
        self.settings_page.capturing = None;
        self.settings_page.editor_open = false;
        Task::batch([front, self.show_agent_shell(shell)])
    }

    /// The branch of the tree the agent in `shell` works in, else its
    /// folder's name.
    fn agent_tree(&self, shell: u64) -> Option<String> {
        let tab = self.tabs.iter().find(|t| t.terminal.owns(shell))?;
        let folder = tab
            .terminal
            .agent_cards(&[])
            .find(|card| card.shell == shell)?
            .folder;
        tab.worktrees.tree_name(&folder).or_else(|| {
            folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
    }
}

/// The shells whose banners are clicked.
pub(super) fn clicks() -> impl Stream<Item = Message> {
    iced::stream::channel(
        1,
        async |mut out: iced::futures::channel::mpsc::Sender<Message>| {
            loop {
                let shell = notify::clicked().await;
                let _ = out.send(Message::NoticeClicked(shell)).await;
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_agent::Activity::{Asking, Ended, Waiting, Working};
    use gf_agent::Ask;

    fn ask() -> gf_agent::Activity {
        Asking(Ask::Tool("Bash rm secret".into()))
    }

    #[test]
    fn an_agent_calls_the_user_back_when_it_asks_or_finishes() {
        let called = |before: Option<gf_agent::Activity>, after: Option<gf_agent::Activity>| {
            Call::on(before.as_ref(), after.as_ref(), None)
        };
        for before in [Some(Working), None, Some(Waiting)] {
            let call = called(before, Some(ask())).expect("a call");
            assert!(matches!(call.attention(), UserAttention::Critical));
        }
        let done = called(Some(Working), Some(Waiting)).expect("a call");
        assert!(matches!(done.attention(), UserAttention::Informational));
        // Still asking (the notice after the request), starting work, an
        // answer the user gave, or a session that went away: nothing new.
        assert!(called(Some(ask()), Some(ask())).is_none());
        assert!(called(Some(Waiting), Some(Working)).is_none());
        assert!(called(Some(ask()), Some(Working)).is_none());
        assert!(called(Some(Working), Some(Working)).is_none());
        assert!(called(Some(Working), Some(Ended)).is_none());
        assert!(called(Some(Working), None).is_none());
        assert!(called(None, Some(Waiting)).is_none());
    }

    #[test]
    fn only_long_turns_get_a_banner_and_only_when_asked_for() {
        use AgentNotices::{Asks, AsksAndDone, Off};
        let asks = Call::Asks(Ask::Tool("Bash".into()));
        let done = |secs| Call::Done(Some(Duration::from_secs(secs)));
        assert!(asks.has_banner(Asks) && asks.has_banner(AsksAndDone));
        assert!(!asks.has_banner(Off));
        assert!(done(30).has_banner(AsksAndDone));
        assert!(!done(29).has_banner(AsksAndDone));
        assert!(!Call::Done(None).has_banner(AsksAndDone));
        assert!(!done(300).has_banner(Asks) && !done(300).has_banner(Off));
    }

    #[test]
    fn a_banner_never_says_what_the_agent_wrote() {
        let tool = |s: &str| Call::Asks(Ask::Tool(s.into())).text();
        assert_eq!(tool("Bash rm secret"), "Wants to run Bash");
        assert_eq!(tool("a tool"), "Wants to run a tool");
        assert_eq!(tool(""), "Wants to run a tool");
        assert_eq!(
            Call::Asks(Ask::Question("Which secret?".into())).text(),
            "Has a question for you"
        );
    }

    // Runs an agent in the app's POSIX shell.
    #[cfg(unix)]
    #[test]
    fn a_banner_goes_once_the_agent_has_its_answer() {
        use super::super::Shortcut;
        use super::super::ui_sweep::Ui;
        use crate::features::settings_view;
        if !notify::AVAILABLE {
            return;
        }
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        pollster::block_on(async {
            let mut ui = Ui::open().await;
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let shell = ui.app.tabs[0].terminal.id().expect("shell");
            let root = ui.app.tabs[0].repo.cwd().to_owned();
            let hook = |event: &str| {
                Message::Agent(gf_agent::transport::Envelope {
                    provider: "claude".into(),
                    terminal: Some(shell.to_string()),
                    sent: None,
                    payload: serde_json::json!({
                        "hook_event_name": event,
                        "session_id": "s",
                        "cwd": root,
                        "tool_name": "Bash",
                        "tool_input": {"command": "rm x"},
                    })
                    .to_string()
                    .into_bytes(),
                })
            };
            let number = |ui: &Ui| ui.app.agent_notices.get(&shell).map(|n| n.number);
            // In front, gf itself says it.
            let _ = ui.app.update(hook("PreToolUse"));
            let _ = ui.app.update(hook("PermissionRequest"));
            assert_eq!(number(&ui), None);
            let _ = ui.app.update(hook("PostToolUse"));
            // Behind other windows, a banner does, until it is answered.
            let _ = ui.app.update(Message::WindowFocus(false));
            let _ = ui.app.update(hook("PermissionRequest"));
            let first = number(&ui).expect("a banner");
            let _ = ui.app.update(hook("PostToolUse"));
            assert_eq!(number(&ui), None);
            // The next one is a new banner; news of the old one changes
            // nothing, and one the system refused is forgotten.
            let _ = ui.app.update(hook("PermissionRequest"));
            let second = number(&ui).expect("a banner");
            assert_ne!(first, second);
            let shown = |number| Message::NoticeShown {
                shell,
                number,
                shown: false,
            };
            let _ = ui.app.update(shown(first));
            assert_eq!(number(&ui), Some(second));
            let _ = ui.app.update(shown(second));
            assert_eq!(number(&ui), None);
            let _ = ui.app.update(hook("PostToolUse"));
            // A click leads to the shell, out from under the settings.
            let _ = ui.app.update(hook("PermissionRequest"));
            assert!(number(&ui).is_some());
            let _ = ui.app.update(Message::Key(Shortcut::ToggleTerminal));
            assert!(!ui.app.tabs[0].terminal.visible());
            ui.app.settings_open = true;
            let _ = ui.app.update(Message::NoticeClicked(shell));
            assert!(!ui.app.settings_open);
            assert!(ui.app.tabs[0].terminal.visible());
            assert_eq!(number(&ui), None);
            // Turned off in the settings, and remembered.
            let _ = ui.app.update(hook("PostToolUse"));
            ui.app.settings_open = true;
            let _ = ui
                .app
                .update(Message::Settings(settings_view::Message::AgentNotices(
                    AgentNotices::Off,
                )));
            let _ = ui.app.update(hook("PermissionRequest"));
            assert_eq!(number(&ui), None);
            let saved = gf_config::Settings::load(&ui.app.paths.settings_file()).expect("saved");
            assert_eq!(saved.terminal.agent_notices, AgentNotices::Off);
        });
    }
}
