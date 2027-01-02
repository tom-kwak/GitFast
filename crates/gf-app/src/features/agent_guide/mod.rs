//! Banner under the tabs while AI agents are installed but none reports to
//! gf: a first-time user would not know gf can follow them. It never takes
//! the keyboard, so nothing typed as gf starts can answer it
//! (`app/agent_guide.rs`).

use crate::theme::space;
use gf_agent::Provider;
use iced::widget::{container, row};
use iced::{Alignment, Element, Length};

use crate::theme::{Tokens, style};
use crate::widgets::{self, mono};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// Choose which agents to connect.
    Connect,
    /// Hide the banner for good.
    NotNow,
}

/// `agents` are installed and not connected; `connecting` while their
/// settings are being written.
pub fn view<'a>(
    t: &'a Tokens,
    agents: &[&'static Provider],
    connecting: bool,
) -> Element<'a, Message> {
    let logos = agents
        .iter()
        .filter_map(|agent| widgets::agent_logo(t, agent.key))
        .map(Element::from);
    let text = mono(t, "Connect your AI agents to see what they are doing").width(Length::Fill);
    let connect = if connecting {
        "connecting…"
    } else {
        "connect"
    };
    let bar = row![
        iced::widget::Row::with_children(logos).spacing(space::S),
        text,
        widgets::text_button(t, connect, None, (!connecting).then_some(Message::Connect)),
        widgets::toolbar_button(t, "not now", None, (!connecting).then_some(Message::NotNow)),
    ]
    .spacing(space::M)
    .align_y(Alignment::Center);
    container(bar)
        .padding(t.pad(3.0, 8.0))
        .width(Length::Fill)
        // An offer, not a warning: the accent looks like an error here.
        .style(style::banner(t, t.border, 0.25))
        .into()
}
