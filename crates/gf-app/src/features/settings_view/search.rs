//! The list of sections and the search above it: a query narrows the list
//! to the sections that have it, each with the settings that matched.

use crate::theme::space as scale;
use iced::widget::{Column, container, operation, row, space, text_input};
use iced::{Element, Length, Padding, Task};

use super::parts::desc;
use super::{Message, Page, Section};
use crate::keymap::ACTIONS;
use crate::theme::{Tokens, style};
use crate::widgets::{self, mono, withhold::withhold};

const ID: &str = "gf-settings-search";

/// The settings of a section by the name its row has, with other words one
/// may look for them by. KEYBOARD's are the shortcuts.
pub fn entries(section: Section) -> &'static [(&'static str, &'static str)] {
    match section {
        Section::General => &[
            ("version", "update upgrade release"),
            ("check for updates automatically", "update upgrade"),
            (
                "folder for cloned repositories",
                "clone workspace directory",
            ),
            ("notify me about AI agents", "notifications alerts"),
            ("confirm before changes", "confirmations ask dialog"),
        ],
        Section::Appearance => &[
            ("light or dark", "mode system color"),
            ("theme", "style color studio mono classic"),
            ("corners", "shape rounded square radius"),
            ("density", "compact comfortable spacing height"),
            ("text size", "font zoom"),
        ],
        Section::Keyboard => &[],
        Section::Editor => &[
            ("code editor", "external vscode ide open"),
            ("terminal", "shell"),
            ("terminal history", "scrollback lines"),
            ("use ⌥ as the Meta key", "option alt shell"),
        ],
        Section::Git => &[
            ("Git gf uses", "executable path program"),
            (
                "copy local files to new worktrees",
                "env ignored worktreeinclude",
            ),
        ],
        Section::Accounts => &[
            (
                "saved logins",
                "account token password github gitlab https credential",
            ),
            ("SSH servers", "keys"),
        ],
        Section::Connections => &[("AI agents", "claude codex connect hook mcp messages")],
        Section::Roles => &[("agent instructions", "roles prompt")],
        Section::Jira => &[("ticket links", "jira issue tracker project key")],
    }
}

/// The settings of `section` that `query` (lowercase) is in.
fn matching(section: Section, query: &str) -> Vec<&'static str> {
    let has = |text: &str| text.to_lowercase().contains(query);
    let listed = entries(section)
        .iter()
        .filter(|(name, words)| has(name) || has(words))
        .map(|(name, _)| *name);
    let keys = ACTIONS
        .iter()
        .filter(|action| section == Section::Keyboard && has(action.title()))
        .map(|action| action.title());
    listed.chain(keys).collect()
}

/// What the list shows for `query`: every section while it is empty, else
/// those found, each with its settings that matched.
fn found(query: &str) -> Vec<(Section, Vec<&'static str>)> {
    let query = query.trim().to_lowercase();
    Section::ALL
        .into_iter()
        .filter_map(|section| {
            if query.is_empty() {
                return Some((section, Vec::new()));
            }
            let settings = matching(section, &query);
            let named = section.title().to_lowercase().contains(&query);
            (named || !settings.is_empty()).then_some((section, settings))
        })
        .collect()
}

/// The sections listed for `query`.
pub fn sections(query: &str) -> Vec<Section> {
    found(query)
        .into_iter()
        .map(|(section, _)| section)
        .collect()
}

/// The section listed above (`back`) or below `from`; stays at either end.
pub fn step(query: &str, from: Section, back: bool) -> Section {
    let listed = sections(query);
    let next = match listed.iter().position(|s| *s == from) {
        Some(at) if back => at.saturating_sub(1),
        Some(at) => at + 1,
        None => 0,
    };
    listed.get(next).copied().unwrap_or(from)
}

pub fn focus<M: Send + 'static>() -> Task<M> {
    operation::focus(ID)
}

pub(super) fn field<'a>(t: &'a Tokens, query: &str) -> Element<'a, Message> {
    let input = text_input("Search settings", query)
        .id(ID)
        .on_input(Message::Search)
        .font(widgets::text_font(t))
        .size(t.font_size)
        .padding(t.field_pad())
        .style(style::field_input(t));
    withhold(input)
}

/// The sections, under the name of their group.
pub(super) fn nav<'a>(t: &'a Tokens, page: &'a Page) -> Element<'a, Message> {
    let searching = !page.search.trim().is_empty();
    let found = found(&page.search);
    let mut nav = Column::new().spacing(scale::XXS);
    if found.is_empty() {
        nav = nav.push(container(desc(t, "No settings match.")).padding(t.pad(4.0, 6.0)));
    }
    let mut shown = None;
    for (section, settings) in found {
        // Its group is the one started at or above it in the full list.
        let group = Section::ALL
            .into_iter()
            .take_while(|s| *s != section)
            .chain([section])
            .filter_map(Section::group)
            .last();
        if group != shown {
            let top = if shown.is_none() { 0.0 } else { t.gap(12.0) };
            let name = group.map(|group| desc(t, t.title(group)));
            nav = nav.push(container(row![].push(name)).padding(Padding {
                top,
                bottom: 2.0,
                left: 6.0,
                ..Padding::ZERO
            }));
            shown = group;
        }
        let selected = section == page.section;
        let number = Section::ALL.iter().position(|s| *s == section).unwrap_or(0) + 1;
        let label = row![
            widgets::pointer_mark(t, selected),
            mono(t, t.title(section.title())),
            space().width(Length::Fill),
            desc(t, format!("⌘{number}")),
        ]
        .spacing(scale::S);
        nav = nav.push(widgets::list_row(
            t,
            label,
            selected,
            Message::Section(section),
        ));
        if searching {
            for name in settings {
                let label = row![space().width(t.cols(2)), desc(t, t.action(name))];
                let pick = Message::Found(section, name);
                nav = nav.push(widgets::list_row(t, label, false, pick));
            }
        }
    }
    nav.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_query_lists_every_section() {
        assert_eq!(sections("  "), Section::ALL);
    }

    #[test]
    fn a_setting_is_found_by_its_name_or_another_word_for_it() {
        assert_eq!(matching(Section::Appearance, "font"), ["text size"]);
        assert_eq!(sections("Scrollback"), [Section::Editor]);
        assert!(sections("command log").contains(&Section::Keyboard));
        assert!(sections("no such setting").is_empty());
    }

    #[test]
    fn the_arrows_walk_only_what_is_listed() {
        assert_eq!(step("token", Section::Accounts, false), Section::Accounts);
        assert_eq!(step("", Section::General, false), Section::Appearance);
        assert_eq!(step("", Section::General, true), Section::General);
        assert_eq!(step("", Section::Jira, false), Section::Jira);
    }
}
