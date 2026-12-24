//! What the list and the picked request look like.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_core::model::LineKind;
use gf_hosting::model::{
    AutoMergeState, Blocker, Capability, ChangeDetail, ChangeScope, ChangeState, ChangeSummary,
    Check, CheckState, Comment, HeadRepo, Importance, Mergeability, Resolution, ReviewState,
    ThreadPlace, User, Verdict,
};
use iced::widget::text::Wrapping;
use iced::widget::{
    Column, button, column, container, markdown, row, space, text_editor, text_input,
};
use iced::{Color, Element, Length, Padding};

use super::code::{Excerpt, Spot};
use super::{
    BODY_ID, ConnectError, Connection, Draft, LIST_ID, LOG_ID, Load, Message, Picked, SEARCH_ID,
    Section, ShownThread, State, Write, write,
};
use crate::feature::Cx;
use crate::features::diff_view::LineKey;
use crate::theme::{TextWidth, Tokens, style};
use crate::widgets::select_area::{passage, select_area};
use crate::widgets::virtual_list::virtual_list;
use crate::widgets::withhold::withhold;
use crate::widgets::{self, colored, dim, format, mono};
use gf_hosting::HostingError;

/// Two lines of text: the title, then who, where and when.
pub(super) fn row_height(t: &Tokens) -> f32 {
    t.row(3.1)
}

/// `2h`, of a server's time.
fn age(at: Option<i64>) -> Option<String> {
    let at = u64::try_from(at?).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(format::age(now.saturating_sub(Duration::from_secs(at))))
}

/// `text` cut to `width`, with `…` for the rest.
fn fit(t: &Tokens, text: &str, width: f32) -> String {
    let wide = |text: &str| t.text_width(TextWidth::of(text));
    if wide(text) <= width {
        return text.to_owned();
    }
    let mut left = width - wide("…");
    let mut letter = [0; 4];
    let end = text.char_indices().find_map(|(at, c)| {
        left -= wide(c.encode_utf8(&mut letter));
        (left < 0.0).then_some(at)
    });
    format!("{}…", text[..end.unwrap_or(text.len())].trim_end())
}

fn state_tag<'a>(t: &'a Tokens, summary: &ChangeSummary) -> Element<'a, Message> {
    let (word, color) = match summary.state {
        ChangeState::Open if summary.draft => ("draft", t.dim),
        ChangeState::Open => ("open", t.added()),
        ChangeState::Merged => ("merged", t.head()),
        ChangeState::Closed => ("closed", t.removed()),
    };
    widgets::status_tag(t, word.into(), None, color)
}

/// One choice of several, filled when it is the current one.
fn choice<'a>(
    t: &'a Tokens,
    label: String,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button(mono(t, label).size(t.small()).wrapping(Wrapping::None))
        .padding(t.pad(1.0, 6.0))
        .style(style::code_tab(t, t.accent(), selected))
        .on_press(on_press)
        .into()
}

fn error_text(error: &HostingError) -> String {
    match error {
        HostingError::RateLimited {
            retry_after: Some(wait),
        } => format!("{error}: try again in {}", format::age(*wait)),
        _ => error.to_string(),
    }
}

/// What went wrong and what to do about it.
fn failure<'a>(t: &'a Tokens, error: &HostingError) -> Element<'a, Message> {
    let token = matches!(error, HostingError::Refused | HostingError::Forbidden(_));
    let action = if token {
        widgets::text_button(t, "update the token", None, Some(Message::LogIn))
    } else {
        widgets::text_button(t, "try again", None, Some(Message::Reload))
    };
    notice(t, error_text(error), action)
}

fn notice<'a>(t: &'a Tokens, text: String, action: Element<'a, Message>) -> Element<'a, Message> {
    container(column![colored(t, format!("⚠ {text}"), t.error()), action].spacing(6))
        .padding(t.pad(6.0, 6.0))
        .into()
}

impl State {
    /// The left column: filters over the list.
    pub fn list_view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let Some(link) = &self.link else {
            return space().into();
        };
        let title = format!("{}S", link.terms.change.to_uppercase());
        let reload = widgets::icon_button(
            t,
            "↻",
            t.accent(),
            "read the list and the open one again",
            Message::Reload,
        );
        let new = widgets::tip(
            t,
            widgets::text_button(t, "+ new", Some("n"), Some(Message::New)),
            "make one from this branch, in the browser".into(),
        );
        let actions = row![new, reload]
            .spacing(4)
            .align_y(iced::Alignment::Center);
        widgets::panel_with_action(t, title, actions, self.list_body(t))
    }

    fn list_body<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let Some(link) = &self.link else {
            return space().into();
        };
        if link.accounts.len() > 1 {
            let mut ask = column![mono(
                t,
                format!(
                    "Several accounts are saved for {}. Which one is for {}?",
                    link.host, link.project
                )
            )]
            .spacing(6);
            for (i, account) in link.accounts.iter().enumerate() {
                let use_it = Some(Message::UseAccount(i));
                ask = ask.push(widgets::named_button(t, &account.username, use_it));
            }
            return container(ask).padding(t.pad(6.0, 6.0)).into();
        }
        match &self.connection {
            Connection::None | Connection::Opening => {
                return widgets::empty_hint(t, format!("connecting to {}…", link.host));
            }
            Connection::Failed(ConnectError::NoToken) => {
                return notice(
                    t,
                    format!("the saved token for {} is gone", link.host),
                    widgets::text_button(t, "log in", None, Some(Message::LogIn)),
                );
            }
            Connection::Failed(ConnectError::Failed(error)) => return failure(t, error),
            Connection::Ready(_) => {}
        }
        let states = [
            ("Open", ChangeState::Open),
            ("Merged", ChangeState::Merged),
            ("Closed", ChangeState::Closed),
        ]
        .map(|(label, state)| {
            let selected = self.filter.state == Some(state);
            choice(t, label.into(), selected, Message::State(state))
        });
        let scopes = [
            ("Everyone", ChangeScope::All),
            ("Mine", ChangeScope::Mine),
            ("To review", ChangeScope::ReviewRequested),
        ]
        .map(|(label, scope)| {
            let selected = self.filter.scope == scope;
            choice(t, label.into(), selected, Message::Scope(scope))
        });
        let search = withhold(
            text_input(&t.action("search…  ⏎"), &self.search)
                .id(SEARCH_ID)
                .on_input(Message::Search)
                .on_submit(Message::SearchNow)
                .font(widgets::text_font(t))
                .size(t.font_size)
                .padding(t.pad(3.0, 5.0))
                .style(style::field_input(t)),
        );
        let list: Element<'a, Message> = if let Some(error) = &self.list_error {
            failure(t, error)
        } else if self.rows.is_empty() && self.listing {
            widgets::empty_hint(t, "loading…")
        } else if self.rows.is_empty() {
            let hint = if self.next.is_some() {
                "none on this page"
            } else {
                "none here: try another filter"
            };
            widgets::empty_hint(t, hint)
        } else {
            virtual_list(
                LIST_ID,
                self.rows.len(),
                row_height(t),
                0.0,
                self.scroll,
                move |i| self.row(t, &self.rows[i]),
                Message::Scrolled,
            )
        };
        let more = self.next.is_some().then(|| {
            let (label, press) = if self.listing {
                ("loading…", None)
            } else {
                ("load more", Some(Message::More))
            };
            widgets::text_button(t, label, None, press)
        });
        column![
            row(states).spacing(2),
            row(scopes).spacing(2),
            search,
            container(list).height(Length::Fill),
            more,
        ]
        .spacing(4)
        .into()
    }

    fn row<'a>(&'a self, t: &'a Tokens, summary: &'a ChangeSummary) -> Element<'a, Message> {
        let selected = self
            .picked
            .as_ref()
            .is_some_and(|picked| picked.number == summary.number);
        let sigil = self.link.as_ref().map_or('#', |link| link.terms.sigil);
        let login = &summary.author.login;
        let about = match &summary.branches {
            Some(branches) => format!("{login} · {}", branches.head),
            None => login.clone(),
        };
        let first = row![
            widgets::code(t, format!("{sigil}{}", summary.number))
                .color(t.dim)
                .wrapping(Wrapping::None),
            iced::widget::responsive(move |room| {
                let title = fit(t, &summary.title, room.width);
                mono(t, title).wrapping(Wrapping::None).into()
            })
            .height(t.font_size * 1.3),
        ]
        .spacing(t.char_width());
        // Open is what the list usually shows: only the others are told.
        let tag =
            (summary.draft || summary.state != ChangeState::Open).then(|| state_tag(t, summary));
        // A long branch is cut before the age is.
        let about = iced::widget::responsive(move |room| {
            let about = fit(t, &about, room.width * t.font_size / t.small());
            dim(t, about)
                .size(t.small())
                .wrapping(Wrapping::None)
                .into()
        })
        .height(t.small() * 1.3);
        let age =
            age(summary.updated_at).map(|age| dim(t, age).size(t.small()).wrapping(Wrapping::None));
        let second = row![tag, about, age]
            .spacing(t.char_width())
            .align_y(iced::Alignment::Center);
        let lines = container(column![first, second].spacing(1))
            .center_y(Length::Fill)
            .clip(true);
        let press = Message::Pick(summary.number);
        iced::widget::mouse_area(widgets::list_row_flush(t, lines, selected, press))
            .on_right_press(Message::Menu(summary.number))
            .into()
    }

    /// Over the picked request, whatever section shows: what it is, where
    /// it stands and what can be done with it. `None` with nothing picked.
    pub fn picked_head<'a>(&'a self, cx: Cx<'a>) -> Option<Element<'a, Message>> {
        let t = cx.tokens;
        let (picked, link) = self.picked.as_ref().zip(self.link.as_ref())?;
        let summary = self.summary(picked.number);
        let title = row![
            widgets::code(t, format!("{}{}", link.terms.sigil, picked.number))
                .size(t.font_size * 1.15)
                .color(t.dim),
            mono(t, summary.map_or("", |s| s.title.as_str()))
                .size(t.font_size * 1.15)
                .width(Length::Fill),
        ]
        .spacing(t.char_width());
        let about = summary.map(|summary| {
            let branches = picked
                .detail()
                .map(|detail| &detail.branches)
                .or(summary.branches.as_ref());
            let branches = branches.map(|b| {
                let head = match &b.head_repo {
                    HeadRepo::Same => b.head.clone(),
                    HeadRepo::Fork(Some(fork)) => format!("{fork}:{}", b.head),
                    HeadRepo::Fork(None) => format!("a fork's {}", b.head),
                    HeadRepo::Gone => format!("{} of a deleted fork", b.head),
                };
                row![
                    colored(t, head, t.branch()),
                    dim(t, " → "),
                    colored(t, b.base.clone(), t.branch()),
                ]
            });
            let draft = summary.draft && summary.state == ChangeState::Open;
            // Their tab says how the checks went.
            let checks_told = matches!(&picked.checks, Load::Ready(r) if r.state.is_some());
            row![
                state_tag(t, summary),
                dim(t, summary.author.login.as_str()),
                branches,
                age(summary.updated_at).map(|age| {
                    // `now` needs no "ago".
                    let ago = if age == "now" { "" } else { " ago" };
                    dim(t, format!("updated {age}{ago}"))
                }),
                (!draft)
                    .then(|| picked.detail().and_then(|d| standing(t, d, checks_told)))
                    .flatten(),
            ]
            .spacing(t.char_width() * 1.5)
            .align_y(iced::Alignment::Center)
            .wrap()
        });
        let sections = Section::ALL.into_iter().zip(1..).map(|(section, key)| {
            let tab = self.section_tab(t, picked, section);
            widgets::tip(t, tab, format!("{} · press {key}", section.label()))
        });
        let stale = picked.outdated().map(|error| failure(t, error));
        let failed = self.failed(t);
        let lines = column![title, about, stale, failed, row(sections).spacing(2)]
            .spacing(6)
            .width(Length::Fill);
        let lines = row![lines, self.actions(t, picked)].spacing(t.char_width() * 2.0);
        Some(
            container(lines)
                .padding(t.look.panel_padding)
                .width(Length::Fill)
                .style(style::panel(t))
                .into(),
        )
    }

    /// The end of its title: its page, and the menu of all else that can be
    /// done with it.
    fn actions<'a>(&self, t: &'a Tokens, picked: &Picked) -> Element<'a, Message> {
        // Editing and merging are the server's own page's to do: its rules,
        // its options and its warnings are there.
        let page = if self.is_open(picked) {
            "view, edit or merge in browser · press v"
        } else {
            "view in browser · press v"
        };
        let more = picked.detail().is_some().then_some(Message::Others);
        row![
            widgets::icon_button(t, "↗", t.accent(), page, Message::OpenPage),
            widgets::icon_button_maybe(
                t,
                "⋯",
                t.accent(),
                "check it out here, and what else can be done with it · press .",
                more
            ),
        ]
        .spacing(2)
        .into()
    }

    /// A section with how much is in it, once that is known.
    fn section_tab<'a>(
        &self,
        t: &'a Tokens,
        picked: &Picked,
        section: Section,
    ) -> Element<'a, Message> {
        let selected = self.section == section;
        let plural = |count: usize, what: &str| match count {
            0 => None,
            1 => Some(format!("1 {what}")),
            _ => Some(format!("{count} {what}s")),
        };
        let (count, color) = match section {
            Section::Overview => {
                let threads = picked.threads().iter();
                let comments = threads.map(|shown| shown.thread.comments.len()).sum();
                (plural(comments, "comment"), t.dim)
            }
            Section::Files => {
                let files = picked.diff.as_ref().map_or(0, |diff| diff.files.len());
                ((files > 0).then(|| files.to_string()), t.dim)
            }
            Section::Checks => match &picked.checks {
                Load::Ready(report) => match report.state {
                    Some(CheckState::Failed) => {
                        let failed = |check: &&Check| check.state == CheckState::Failed;
                        let count = report.checks.iter().filter(failed).count();
                        (Some(format!("{count} failed")), t.removed())
                    }
                    Some(state) => {
                        let (_, word, color) = check_look(t, state);
                        (Some(word.to_owned()), color)
                    }
                    None => (None, t.dim),
                },
                _ => (None, t.dim),
            },
        };
        let count = count.map(|count| {
            let count = mono(t, count).size(t.small()).wrapping(Wrapping::None);
            // On the filled tab only its own text color can be read.
            if selected { count } else { count.color(color) }
        });
        let label = mono(t, t.action(section.label()))
            .size(t.small())
            .wrapping(Wrapping::None);
        button(
            row![label, count]
                .spacing(t.char_width())
                .align_y(iced::Alignment::Center),
        )
        .padding(t.pad(1.0, 6.0))
        .style(style::code_tab(t, t.accent(), selected))
        .on_press(Message::Section(section))
        .into()
    }

    /// The open section, except for a diff that is ready: the app draws it.
    pub fn picked_body<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let Some(picked) = &self.picked else {
            let what = self.link.as_ref().map_or("", |link| link.terms.change);
            return framed(
                t,
                widgets::empty_hint(t, format!("pick a {what} on the left")),
            );
        };
        let detail = match &picked.detail {
            Load::Idle | Load::Loading => return framed(t, widgets::empty_hint(t, "loading…")),
            Load::Failed(error) => return framed(t, failure(t, error)),
            Load::Ready(detail) => detail,
        };
        match self.section {
            Section::Overview => {
                let read = column![
                    part(t, "DESCRIPTION", overview(t, picked, detail)),
                    part(t, "COMMENTS AND REVIEWS", self.conversation(t, picked)),
                ]
                .spacing(t.row(0.6));
                column![
                    iced::widget::scrollable(selectable(read))
                        .id(BODY_ID)
                        .on_scroll(|view| Message::Read(view.absolute_offset().y))
                        .width(Length::Fill)
                        .height(Length::Fill),
                    self.composer(t, picked),
                ]
                .spacing(6)
                .into()
            }
            Section::Checks => framed(t, self.checks(t, picked)),
            Section::Files => framed(
                t,
                match &picked.range {
                    Load::Failed(why) => {
                        let again = Some(Message::Section(Section::Files));
                        notice(
                            t,
                            why.clone(),
                            widgets::text_button(t, "try again", None, again),
                        )
                    }
                    _ => widgets::empty_hint(t, "fetching its commits…"),
                },
            ),
        }
    }

    /// The comments and reviews, under the description.
    fn conversation<'a>(&'a self, t: &'a Tokens, picked: &'a Picked) -> Element<'a, Message> {
        let threads = match &picked.threads {
            Load::Idle | Load::Loading => {
                return widgets::empty_hint(t, "loading…");
            }
            Load::Failed(error) => {
                let again = Some(Message::Section(Section::Overview));
                let again = widgets::text_button(t, "try again", None, again);
                return notice(t, error_text(error), again);
            }
            Load::Ready(threads) if threads.is_empty() => {
                return widgets::empty_hint(t, "none yet");
            }
            Load::Ready(threads) => threads,
        };
        let hidden = threads.len().saturating_sub(picked.threads_shown);
        let earlier = (hidden > 0).then(|| {
            let label = format!("show earlier ({hidden})");
            widgets::text_button(t, &label, None, Some(Message::EarlierThreads))
        });
        let shown = threads[hidden..]
            .iter()
            .map(|thread| self.thread(t, picked, thread, Beside::Description));
        column![earlier, Column::with_children(shown).spacing(t.row(0.7))]
            .spacing(8)
            .into()
    }
}

/// A box to write in; ⌘⏎ does `submit`.
fn editor<'a>(
    t: &'a Tokens,
    id: &'static str,
    content: &'a text_editor::Content,
    placeholder: &str,
    on_action: impl Fn(text_editor::Action) -> Message + 'a,
    submit: Message,
) -> Element<'a, Message> {
    withhold(
        text_editor(content)
            .id(id)
            .placeholder(t.action(placeholder))
            .padding(t.pad(5.0, 4.0))
            .on_action(on_action)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .min_height(t.font_size * 4.0)
            .max_height(t.font_size * 12.0)
            .key_binding(move |key| {
                use iced::keyboard::{Key, key::Named};
                if key.modifiers.command() && matches!(key.key.as_ref(), Key::Named(Named::Enter)) {
                    Some(text_editor::Binding::Custom(submit.clone()))
                } else {
                    text_editor::Binding::from_key_press(key)
                }
            })
            .style(style::text_area(t)),
    )
}

/// The code a comment is about, as the diff shows it.
fn quoted<'a>(t: &'a Tokens, code: &'a Excerpt) -> Element<'a, Message> {
    let above = (code.hidden > 0).then(|| {
        let s = if code.hidden == 1 { "" } else { "s" };
        dim(t, format!("      ⋯ {} more line{s} above", code.hidden))
    });
    let lines = code.lines.iter().map(|line| {
        let (marker, changed) = match line.kind {
            LineKind::Context => (' ', t.fg),
            LineKind::Added => ('+', t.added()),
            LineKind::Removed => ('-', t.removed()),
        };
        let color = if line.meant { changed } else { t.dim };
        // Only the lines meant are lit; the rest leads up to them.
        let background = style::diff_line_color(t, line.kind)
            .filter(|_| line.meant)
            .map(iced::Background::Color);
        let line = row![
            widgets::code(t, format!("{:>5} ", line.number))
                .size(t.small())
                .color(t.dim),
            widgets::code(t, format!("{marker} ")).color(color),
            passage(
                Arc::from([iced::widget::span(line.text.clone())]),
                t.font_size,
                crate::platform::mono_font(),
                t.diff_selection,
            )
            .color(color)
            .wrapping(Wrapping::None),
        ]
        .align_y(iced::Alignment::Center);
        container(line)
            .width(Length::Fill)
            .clip(true)
            .style(move |_| container::Style {
                background,
                ..container::Style::default()
            })
            .into()
    });
    container(column![above, Column::with_children(lines)])
        .padding(t.pad(6.0, 0.0))
        .width(Length::Fill)
        .style(style::panel(t))
        .into()
}

/// Where a comment is: a way to its lines.
fn place_button<'a>(
    t: &'a Tokens,
    place: String,
    tip: &str,
    press: Message,
) -> Element<'a, Message> {
    let label = widgets::code(t, place)
        .color(t.control(t.accent()))
        .wrapping(Wrapping::None);
    let button = button(label)
        .padding(t.pad(0.0, 2.0))
        .style(style::row_button(t, false))
        .on_press(press);
    widgets::tip(t, button, tip.to_owned())
}

/// A box to write in before it is opened: it looks like a field, so that it
/// is plain where to click to write.
fn closed_box<'a>(
    t: &'a Tokens,
    label: &str,
    key: Option<&'a str>,
    open: Message,
) -> Element<'a, Message> {
    let line = row![
        dim(t, t.action(label)).width(Length::Fill),
        key.map(|key| dim(t, key)),
    ];
    button(line)
        .width(Length::Fill)
        .padding(t.pad(4.0, 8.0))
        .style(style::closed_field(t))
        .on_press(open)
        .into()
}

/// Where a thread is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// In the overview: it brings its code along.
    Description,
    /// In the diff, under its line.
    Diff,
}

/// A button that says why it cannot be used.
fn explained<'a>(
    t: &'a Tokens,
    label: &str,
    tip: &str,
    blocked: Option<String>,
    press: Message,
) -> Element<'a, Message> {
    let button = widgets::text_button(t, label, None, blocked.is_none().then_some(press));
    widgets::tip(t, button, blocked.unwrap_or_else(|| tip.to_owned()))
}

pub(super) fn log_row_height(t: &Tokens) -> f32 {
    t.row(1.35)
}

impl State {
    /// Why the last attempt failed.
    fn failed<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        let failure = self.writing.failure.as_ref()?;
        let here = self.picked.as_ref().map(|picked| picked.number);
        if Some(failure.number) != here {
            return None;
        }
        let text = format!("⚠ {}: {}", failure.text, error_text(&failure.error));
        let token = matches!(
            failure.error,
            HostingError::Refused | HostingError::Forbidden(_)
        );
        let login =
            token.then(|| widgets::text_button(t, "update the token", None, Some(Message::LogIn)));
        let line = row![
            colored(t, text, t.error()).width(Length::Fill),
            login,
            widgets::icon_button(t, "✕", t.dim, "hide", Message::DropFailure),
        ];
        Some(line.spacing(6).align_y(iced::Alignment::Center).into())
    }

    /// Under the conversation: a comment, or the words of a review.
    fn composer<'a>(&'a self, t: &'a Tokens, picked: &'a Picked) -> Element<'a, Message> {
        let number = picked.number;
        let Some(content) = self.writing.content(number, &Draft::Comment) else {
            return space().into();
        };
        let lines = self.writing.lines(number);
        if self.writing.composing != Some(number) {
            let label = if !lines.is_empty() {
                "finish the review (not sent yet)…"
            } else if !content.text().trim().is_empty() {
                "finish the comment (not sent yet)…"
            } else {
                "write a comment or a review…"
            };
            return closed_box(t, label, Some("c"), Message::Composer);
        }
        let kept = lines.iter().enumerate().map(|(i, line)| {
            let place = write::place(&line.comment.anchor);
            let head = row![
                place_button(t, place, "change it, at its lines", Message::EditLine(i)),
                space().width(Length::Fill),
                widgets::text_button(t, "edit", None, Some(Message::EditLine(i))),
                widgets::icon_button(t, "✕", t.dim, "leave it out", Message::DropLine(i)),
            ]
            .spacing(t.char_width())
            .align_y(iced::Alignment::Center);
            let code = line.code.as_ref().map(|code| quoted(t, code));
            column![head, code, plain(t, line.comment.body.clone())]
                .spacing(4)
                .into()
        });
        let kept = (!lines.is_empty()).then(|| {
            let count = lines.len();
            let s = if count == 1 { "" } else { "s" };
            let list = Column::with_children(kept).spacing(8);
            column![
                dim(
                    t,
                    format!("{count} comment{s} on lines, sent with the review:")
                ),
                widgets::scroll_up_to(selectable(list), t.row(14.0)),
            ]
            .spacing(2)
        });
        let send = Message::Write(Write::Comment);
        let label = if lines.is_empty() {
            "Comment"
        } else {
            "Send comments"
        };
        let sending = self.writing.busy();
        let label = if sending { "Sending…" } else { label };
        let blocked = self.review_blocked(None);
        // Told in the open, not only when the pointer finds the button.
        let why = blocked
            .clone()
            .filter(|_| !sending && self.answered(number, &Draft::Comment))
            .map(|why| dim(t, why));
        let comment = widgets::primary_button(
            t,
            label,
            Some("⌘⏎"),
            blocked.is_none().then_some(send.clone()),
        );
        let comment = widgets::tip(
            t,
            comment,
            blocked.unwrap_or_else(|| "send it to the server".into()),
        );
        let open = self.is_open(picked);
        let review = |label, tip, verdict| {
            let press = Message::Write(Write::Review(verdict));
            open.then(|| explained(t, label, tip, self.review_blocked(Some(verdict)), press))
        };
        let buttons = row![
            comment,
            review(
                "approve",
                "approve it, with what is written as its words",
                Verdict::Approve
            ),
            review(
                "request changes",
                "ask for changes, with what is written as the reason",
                Verdict::RequestChanges
            ),
            container(why).width(Length::Fill),
            widgets::text_button(t, "cancel", Some("Esc"), Some(Message::CloseComposer)),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let typing = editor(
            t,
            write::COMPOSER_ID,
            content,
            "write a comment or a review (Markdown)…",
            |action| Message::Compose(Draft::Comment, action),
            send,
        );
        container(column![kept, typing, buttons].spacing(6))
            .padding(t.look.panel_padding)
            .style(style::panel(t))
            .into()
    }

    /// Under the diff: how many comments wait, or how to write one.
    pub fn lines_view<'a>(&'a self, cx: Cx<'a>) -> Option<Element<'a, Message>> {
        let t = cx.tokens;
        let picked = self.picked.as_ref()?;
        let open = self.lines_open();
        let content = if let Some(chosen) = open.filter(|_| self.placed.open.is_none()) {
            // The diff has lost its lines: what was typed is not lost.
            self.lines_box(t, chosen, true)
        } else {
            let hint = if open.is_none() {
                "drag over lines to comment on them"
            } else {
                "nothing is sent until the review is"
            };
            let unsent = self.unsent_lines(t, picked.number);
            // As tall with a button as without: the diff must not jump.
            container(unsent.unwrap_or_else(|| dim(t, t.action(hint)).into()))
                .height(t.row(1.9))
                .align_y(iced::Alignment::Center)
                .into()
        };
        Some(
            container(content)
                .padding(t.look.panel_padding)
                .width(Length::Fill)
                .style(style::panel(t))
                .into(),
        )
    }

    /// Under a line of the diff: its threads, the comments that wait for
    /// the review and the box to write one.
    pub fn note<'a>(&'a self, cx: Cx<'a>, key: LineKey) -> Element<'a, Message> {
        let t = cx.tokens;
        let Some(picked) = &self.picked else {
            return space().into();
        };
        let here = |shown: &&ShownThread| shown.spot.map(Spot::key) == Some(key);
        let threads = picked.threads().iter().filter(here);
        let threads = threads.map(|shown| self.thread(t, picked, shown, Beside::Diff));
        let placed = self.placed.unsent.iter().enumerate();
        let unsent = placed.filter(|(_, at)| **at == Some(key));
        let unsent = unsent.filter_map(|(i, _)| {
            let line = self.writing.lines(picked.number).get(i)?;
            Some(unsent_line(t, i, line))
        });
        let open = self.lines_open().filter(|_| self.placed.open == Some(key));
        let open = open.map(|chosen| {
            let content = self.lines_box(t, chosen, false);
            container(content)
                .padding(10)
                .width(Length::Fill)
                .style(style::panel(t))
                .into()
        });
        let all = Column::with_children(threads.chain(unsent).chain(open)).spacing(6);
        container(selectable(all))
            .padding(t.pad(6.0, 8.0))
            .max_width(t.cols(NOTE_COLUMNS))
            .into()
    }

    /// The box for a comment on lines, with their code unless it is right
    /// above.
    fn lines_box<'a>(
        &'a self,
        t: &'a Tokens,
        chosen: &'a write::Chosen,
        with_code: bool,
    ) -> Element<'a, Message> {
        let Some(content) = self.writing.content(chosen.number, &Draft::Lines) else {
            return space().into();
        };
        let empty = content.text().trim().is_empty();
        let typing = editor(
            t,
            write::LINES_ID,
            content,
            "comment on these lines (Markdown)…",
            |action| Message::Compose(Draft::Lines, action),
            Message::KeepLines,
        );
        let keep = (!empty).then_some(Message::KeepLines);
        let code = chosen.code.as_ref().filter(|_| with_code);
        column![
            widgets::code(t, write::place(&chosen.anchor)).color(t.dim),
            code.map(|code| quoted(t, code)),
            typing,
            row![
                widgets::tip(
                    t,
                    widgets::primary_button(t, "Add to review", Some("⌘⏎"), keep),
                    "nothing is sent until the review is".into(),
                ),
                widgets::text_button(t, "cancel", Some("Esc"), Some(Message::CloseLines)),
            ]
            .spacing(4),
        ]
        .spacing(6)
        .into()
    }

    /// How many comments on lines wait for the review.
    fn unsent_lines<'a>(
        &'a self,
        t: &'a Tokens,
        number: gf_hosting::model::ChangeNumber,
    ) -> Option<Element<'a, Message>> {
        let count = self.writing.lines(number).len();
        if count == 0 {
            return None;
        }
        let s = if count == 1 { "" } else { "s" };
        let line = row![
            mono(t, format!("{count} comment{s} on lines, not sent yet")).width(Length::Fill),
            widgets::text_button(t, "finish the review…", Some("c"), Some(Message::Composer)),
        ];
        Some(line.spacing(4).align_y(iced::Alignment::Center).into())
    }

    /// What can be done with a thread, or the box for an answer.
    fn answer<'a>(
        &'a self,
        t: &'a Tokens,
        picked: &'a Picked,
        thread: &'a gf_hosting::model::Thread,
    ) -> Element<'a, Message> {
        let draft = Draft::Reply(thread.id.clone());
        let busy = self.writing.busy();
        let content = self.writing.content(picked.number, &draft);
        if self.writing.replying.as_ref() == Some(&thread.id)
            && let Some(content) = content
        {
            let send = Message::Write(Write::Reply(thread.id.clone()));
            let ready = !busy && self.answered(picked.number, &draft);
            let sending = self.writing.is_sending(picked.number, &draft);
            let label = if sending { "Sending…" } else { "Reply" };
            let apart = (!thread.takes_answers).then(|| {
                let note =
                    "sent as a new comment that quotes this one: this server keeps no replies here";
                dim(t, note).size(t.small())
            });
            let press = ready.then(|| send.clone());
            let answer = column![
                editor(
                    t,
                    write::REPLY_ID,
                    content,
                    "reply… (Markdown)",
                    move |action| Message::Compose(draft.clone(), action),
                    send,
                ),
                row![
                    widgets::primary_button(t, label, Some("⌘⏎"), press),
                    widgets::text_button(t, "cancel", Some("Esc"), Some(Message::ReplyTo(None))),
                ]
                .spacing(4),
                apart,
            ];
            // Room under the buttons when it is scrolled to.
            return container(answer.spacing(6))
                .id(write::reply_box_id())
                .padding(Padding::ZERO.bottom(6.0))
                .into();
        }
        let label = if self.answered(picked.number, &draft) {
            "finish the reply (not sent yet)…"
        } else if thread.takes_answers {
            "reply…"
        } else {
            "quote and reply…"
        };
        let reply = Message::ReplyTo(Some(thread.id.clone()));
        let settle = |label: &'static str, tip, write| {
            let why = self.why_not(Capability::ResolveThreads).map(str::to_owned);
            let blocked = why.or_else(|| busy.then(|| "sending…".to_owned()));
            explained(t, label, tip, blocked, Message::Write(write))
        };
        let settle = match thread.resolution {
            Resolution::None => None,
            Resolution::Open => {
                let write = Write::Resolve(thread.id.clone());
                Some(settle("resolve", "mark it as dealt with", write))
            }
            Resolution::Resolved => {
                let write = Write::Reopen(thread.id.clone());
                Some(settle("reopen", "mark it as not dealt with yet", write))
            }
        };
        row![closed_box(t, label, None, reply), settle]
            .spacing(6)
            .align_y(iced::Alignment::Center)
            .into()
    }

    fn checks<'a>(&'a self, t: &'a Tokens, picked: &'a Picked) -> Element<'a, Message> {
        if let Some(log) = &picked.log {
            return job_log(t, log);
        }
        match &picked.checks {
            Load::Idle | Load::Loading => widgets::empty_hint(t, "loading…"),
            Load::Failed(error) => failure(t, error),
            Load::Ready(report) if report.checks.is_empty() => {
                widgets::empty_hint(t, "no checks ran for its latest commit")
            }
            Load::Ready(report) => {
                let rows = report.checks.iter().map(|check| self.check_row(t, check));
                scrolled(t, Column::with_children(rows).spacing(2))
            }
        }
    }
}

fn job_log<'a>(t: &'a Tokens, log: &'a super::JobLog) -> Element<'a, Message> {
    let retry = Message::Log(log.job.clone(), log.name.clone());
    let head = row![
        widgets::text_button(t, "‹ checks", None, Some(Message::CloseLog)),
        mono(t, log.name.as_str()).width(Length::Fill),
        widgets::icon_button(t, "↻", t.accent(), "read it again", retry.clone()),
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center);
    let body: Element<'a, Message> = match &log.text {
        Load::Idle | Load::Loading => widgets::empty_hint(t, "reading the log…"),
        Load::Failed(error) => notice(
            t,
            error_text(error),
            widgets::text_button(t, "try again", None, Some(retry)),
        ),
        Load::Ready(text) if text.lines.is_empty() => widgets::empty_hint(t, "the log is empty"),
        Load::Ready(text) => virtual_list(
            LOG_ID,
            text.lines.len(),
            log_row_height(t),
            t.cols(text.columns + 2),
            log.scroll,
            move |i| {
                widgets::code(t, text.lines[i].as_str())
                    .wrapping(Wrapping::None)
                    .into()
            },
            Message::LogScrolled,
        ),
    };
    column![head, container(body).height(Length::Fill)]
        .spacing(6)
        .into()
}

pub(super) fn framed<'a>(t: &'a Tokens, content: Element<'a, Message>) -> Element<'a, Message> {
    container(content)
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::panel(t))
        .into()
}

fn scrolled<'a>(t: &Tokens, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    iced::widget::scrollable(
        container(content)
            .padding(t.pad(4.0, 8.0))
            .width(Length::Fill),
    )
    .id(BODY_ID)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Whether it can be merged, or what is in the way, unless that is the
/// checks and `checks_told` says so already.
fn standing<'a>(
    t: &'a Tokens,
    detail: &ChangeDetail,
    checks_told: bool,
) -> Option<Element<'a, Message>> {
    if detail.auto_merge == AutoMergeState::On {
        return Some(colored(t, "merges once it is ready", t.accent()).into());
    }
    let (text, color) = match &detail.mergeability {
        Mergeability::Ready => ("ready to merge".to_owned(), t.added()),
        Mergeability::Checking | Mergeability::Blocked(Blocker::NotOpen) => return None,
        Mergeability::Blocked(Blocker::ChecksRunning | Blocker::ChecksFailed) if checks_told => {
            return None;
        }
        Mergeability::Blocked(blocker) => {
            let text = match blocker {
                Blocker::Conflicts => "has conflicts",
                Blocker::Behind => "behind its base",
                Blocker::ChecksRunning => "waiting for checks",
                Blocker::ChecksFailed => "checks failed",
                Blocker::NeedsApproval => "needs approval",
                Blocker::ChangesRequested => "changes requested",
                Blocker::UnresolvedThreads => "unresolved threads",
                Blocker::Draft | Blocker::NotOpen => return None,
                Blocker::Other(why) => why.as_str(),
            };
            (text.replace('_', " "), t.warning())
        }
    };
    Some(colored(t, text, color).into())
}

fn check_look(t: &Tokens, state: CheckState) -> (&'static str, &'static str, Color) {
    match state {
        CheckState::Passed => ("✓", "passed", t.added()),
        CheckState::Failed => ("✗", "failed", t.removed()),
        CheckState::Running => ("●", "running", t.warning()),
        CheckState::Manual => ("○", "waiting for someone", t.warning()),
        CheckState::Cancelled => ("⊘", "cancelled", t.dim),
        CheckState::Skipped => ("⊘", "skipped", t.dim),
    }
}

fn names(users: &[User]) -> String {
    users
        .iter()
        .map(|user| user.login.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who and what it is about, then the description.
fn overview<'a>(
    t: &'a Tokens,
    picked: &'a Picked,
    detail: &'a ChangeDetail,
) -> Element<'a, Message> {
    let fact = |name: &'static str, value: Element<'a, Message>| {
        row![dim(t, name).width(Length::Fixed(t.cols(11))), value].into()
    };
    let mut facts: Vec<Element<'a, Message>> = Vec::new();
    if !detail.reviewers.is_empty() {
        let reviewers = detail.reviewers.iter().map(|reviewer| {
            let (word, color) = match reviewer.verdict {
                ReviewState::Waiting => ("waiting", t.dim),
                ReviewState::Commented => ("commented", t.fg),
                ReviewState::Approved => ("approved", t.added()),
                ReviewState::ChangesRequested => ("changes requested", t.warning()),
            };
            row![
                mono(t, reviewer.user.login.as_str()),
                colored(t, word, color),
            ]
            .spacing(t.char_width())
            .into()
        });
        let reviewers = row(reviewers).spacing(t.char_width() * 2.0).wrap();
        facts.push(fact("reviewers", reviewers.into()));
    }
    if !detail.assignees.is_empty() {
        facts.push(fact("assignees", mono(t, names(&detail.assignees)).into()));
    }
    if !detail.summary.labels.is_empty() {
        let labels = detail
            .summary
            .labels
            .iter()
            .map(|label| widgets::name_tag(t, label.name.clone(), None, t.tag()));
        facts.push(fact("labels", row(labels).spacing(4).wrap().into()));
    }
    if let Some(milestone) = &detail.milestone {
        facts.push(fact("milestone", mono(t, milestone.title.as_str()).into()));
    }
    let body: Element<'a, Message> = if detail.body.trim().is_empty() {
        dim(t, "no description").into()
    } else {
        written(t, &picked.body)
    };
    let facts = (!facts.is_empty()).then(|| Column::with_children(facts).spacing(4));
    column![facts, body].spacing(12).into()
}

/// A part of the overview under its own title.
fn part<'a>(t: &'a Tokens, title: &str, content: Element<'a, Message>) -> Element<'a, Message> {
    let title = container(widgets::panel_title(t, title, None))
        .padding(t.pad(3.0, 8.0))
        .width(Length::Fill)
        .style(style::inset(t));
    container(column![
        title,
        container(content).padding(t.pad(10.0, 12.0))
    ])
    .padding(1)
    .width(Length::Fill)
    .style(style::panel(t))
    .into()
}

/// The text in it can be selected and copied across its parts.
fn selectable<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    select_area(content, Message::Copy, Message::Link).into()
}

/// Text as it was typed, to be [`selectable`].
fn plain<'a>(t: &Tokens, text: String) -> Element<'a, Message> {
    let spans = Arc::from([iced::widget::span(text)]);
    passage(spans, t.font_size, widgets::text_font(t), t.diff_selection).into()
}

/// Markdown in the app's fonts and colors, to be [`selectable`].
fn written<'a>(t: &'a Tokens, content: &'a markdown::Content) -> Element<'a, Message> {
    let mut look = markdown::Settings::with_text_size(t.font_size, t.iced_theme());
    // Twice the text for `#` is a page's title; this is a part of one.
    look.h1_size = (t.font_size * 1.4).into();
    look.h2_size = (t.font_size * 1.25).into();
    look.h3_size = (t.font_size * 1.1).into();
    look.h4_size = t.font_size.into();
    look.code_size = t.font_size.into();
    look.style.font = widgets::text_font(t);
    look.style.link_color = t.accent();
    look.style.inline_code_color = t.fg;
    look.style.inline_code_highlight.background = t.surface.into();
    markdown::view_with(content.items(), look, &Viewer { t })
}

/// The UI font comes in two weights and upright only: anything else would
/// be drawn in whatever font of the system has it.
fn shipped(
    mut span: iced::advanced::text::Span<'static, markdown::Uri>,
) -> iced::advanced::text::Span<'static, markdown::Uri> {
    if let Some(font) = &mut span.font
        && font.family == crate::theme::font::UI.family
    {
        if font.weight != iced::font::Weight::Normal {
            font.weight = iced::font::Weight::Semibold;
        }
        font.style = iced::font::Style::Normal;
    }
    span
}

/// iced draws code blocks and images on black whatever the theme is.
struct Viewer<'a> {
    t: &'a Tokens,
}

impl<'a> Viewer<'a> {
    fn passage(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
        size: f32,
    ) -> Element<'a, Message> {
        let mut spans = text.spans(settings.style);
        if self.t.look.ui_font {
            spans = spans.iter().cloned().map(shipped).collect();
        }
        passage(spans, size, settings.style.font, self.t.diff_selection).into()
    }
}

impl<'a> markdown::Viewer<'a, Message> for Viewer<'a> {
    fn on_link_click(url: markdown::Uri) -> Message {
        Message::Link(url)
    }

    fn heading(
        &self,
        settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
        index: usize,
    ) -> Element<'a, Message> {
        use markdown::HeadingLevel::{H1, H2, H3, H4, H5, H6};
        let size = match level {
            H1 => settings.h1_size,
            H2 => settings.h2_size,
            H3 => settings.h3_size,
            H4 => settings.h4_size,
            H5 => settings.h5_size,
            H6 => settings.h6_size,
        };
        let above = if index > 0 {
            settings.text_size.0 / 2.0
        } else {
            0.0
        };
        container(self.passage(settings, text, size.0))
            .padding(Padding::ZERO.top(above))
            .into()
    }

    /// iced writes the numbers in its default font, the code's.
    fn ordered_list(
        &self,
        settings: markdown::Settings,
        start: u64,
        bullets: &'a [markdown::Bullet],
    ) -> Element<'a, Message> {
        let items = bullets.iter().zip(start..).map(|(bullet, number)| {
            let (markdown::Bullet::Point { items } | markdown::Bullet::Task { items, .. }) = bullet;
            let inner = markdown::Settings {
                spacing: settings.spacing * 0.6,
                ..settings
            };
            row![
                mono(self.t, format!("{number}."))
                    .align_x(iced::alignment::Horizontal::Right)
                    .width(Length::Fixed(self.t.cols(3))),
                markdown::view_with(items, inner, self),
            ]
            .spacing(settings.spacing)
            .into()
        });
        Column::with_children(items)
            .spacing(settings.spacing * 0.75)
            .into()
    }

    fn paragraph(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
    ) -> Element<'a, Message> {
        self.passage(settings, text, settings.text_size.0)
    }

    /// Never loaded: that would tell its server who reads this.
    fn image(
        &self,
        settings: markdown::Settings,
        url: &'a markdown::Uri,
        title: &'a str,
        alt: &markdown::Text,
    ) -> Element<'a, Message> {
        let _ = (settings, alt);
        let label = if title.is_empty() { "image" } else { title };
        let open = Some(Message::Link(url.clone()));
        widgets::tip(
            self.t,
            widgets::named_button(self.t, label, open),
            url.clone(),
        )
    }

    fn code_block(
        &self,
        settings: markdown::Settings,
        _language: Option<&'a str>,
        code: &'a str,
        _lines: &'a [markdown::Text],
    ) -> Element<'a, Message> {
        let code = passage(
            Arc::from([iced::widget::span(code.trim_end().to_owned())]),
            settings.code_size.0,
            crate::platform::mono_font(),
            self.t.diff_selection,
        )
        .wrapping(Wrapping::None);
        let bar = iced::widget::scrollable::Scrollbar::new()
            .width(4)
            .scroller_width(4);
        container(
            iced::widget::scrollable(container(code).padding(self.t.pad(6.0, 8.0)))
                .direction(iced::widget::scrollable::Direction::Horizontal(bar)),
        )
        .width(Length::Fill)
        .style(style::panel(self.t))
        .into()
    }
}

impl State {
    fn check_row<'a>(&'a self, t: &'a Tokens, check: &'a Check) -> Element<'a, Message> {
        let (mark, word, color) = check_look(t, check.state);
        let optional = check.importance == Importance::Optional;
        let line = row![
            widgets::glyph(t, mark, color),
            mono(t, check.name.as_str()),
            colored(t, word, color).size(t.small()),
            optional.then(|| dim(t, "optional").size(t.small())),
        ]
        .spacing(t.char_width())
        .align_y(iced::Alignment::Center);
        let line: Element<'a, Message> = match &check.web_url {
            Some(url) => widgets::tip(
                t,
                widgets::list_row(t, line, false, Message::Link(url.clone())),
                "open it in the browser".into(),
            ),
            None => container(line).padding(t.pad(1.0, 6.0)).into(),
        };
        let buttons = check.job.as_ref().map(|job| {
            let name = || check.name.clone();
            let why = |capability| self.why_not(capability).map(str::to_owned);
            let ended = matches!(
                check.state,
                CheckState::Passed | CheckState::Failed | CheckState::Cancelled
            );
            // A manual job that has not started has nothing to show.
            let log = (check.state != CheckState::Manual).then(|| {
                explained(
                    t,
                    "log",
                    "read what it wrote",
                    why(Capability::JobLogs),
                    Message::Log(job.clone(), name()),
                )
            });
            let again = ended.then(|| {
                let busy = self.writing.busy().then(|| "sending…".to_owned());
                explained(
                    t,
                    "run again",
                    "run this job again on the server",
                    why(Capability::RetryJobs).or(busy),
                    Message::Write(Write::Retry(job.clone())),
                )
            });
            let more = (!ended).then(|| {
                let open = Message::JobMenu(job.clone(), name());
                widgets::icon_button(t, "…", t.accent(), "what can be done with it", open)
            });
            row![log, again, more].spacing(4)
        });
        row![container(line).width(Length::Fill), buttons]
            .spacing(4)
            .align_y(iced::Alignment::Center)
            .into()
    }

    fn thread<'a>(
        &'a self,
        t: &'a Tokens,
        picked: &'a Picked,
        shown: &'a ShownThread,
        beside: Beside,
    ) -> Element<'a, Message> {
        let thread = &shown.thread;
        let place: Option<Element<'a, Message>> = match &thread.place {
            _ if beside == Beside::Diff => None,
            ThreadPlace::Change => None,
            ThreadPlace::Line(anchor) => Some(place_button(
                t,
                write::place(anchor),
                "show it in the diff",
                Message::ShowInFiles(anchor.clone()),
            )),
            ThreadPlace::File { path, outdated } => {
                let place = if *outdated {
                    format!("{path} (outdated)")
                } else {
                    path.clone()
                };
                Some(widgets::code(t, place).into())
            }
        };
        let settled = thread.resolution == Resolution::Resolved;
        let folded = settled && !picked.unfolded.contains(&thread.id);
        let fold = settled.then(|| {
            let label = if folded { "show" } else { "hide" };
            widgets::text_button(t, label, None, Some(Message::Fold(thread.id.clone())))
        });
        let resolution = match thread.resolution {
            Resolution::None => None,
            Resolution::Open => Some(widgets::status_tag(t, "open".into(), None, t.warning())),
            Resolution::Resolved => {
                Some(widgets::status_tag(t, "resolved".into(), None, t.added()))
            }
        };
        let inner = t.pad(6.0, 10.0);
        if folded {
            // Enough to know which one it was.
            let first = thread.comments.first().map(|comment| {
                let words = comment.body.lines().next().unwrap_or_default();
                dim(t, format!("{}: {words}", comment.author.login)).wrapping(Wrapping::None)
            });
            let first = container(first).width(Length::Fill).clip(true);
            let line = row![place, resolution, first, fold]
                .spacing(t.char_width())
                .align_y(iced::Alignment::Center);
            return container(container(line).padding(inner))
                .width(Length::Fill)
                .style(style::panel(t))
                .into();
        }
        // An open thread says so by its button; only where it stands on
        // lines is there a line to say it on.
        let head = (place.is_some() || fold.is_some()).then(|| {
            let line = row![place, resolution, space().width(Length::Fill), fold]
                .spacing(t.char_width())
                .align_y(iced::Alignment::Center);
            container(line).padding(inner).style(style::inset(t))
        });
        let code = (beside == Beside::Description)
            .then(|| shown.code.as_ref().map(|code| quoted(t, code)))
            .flatten()
            .map(|code| container(code).padding(Padding::new(12.0).bottom(0.0)));
        let mut comments = thread
            .comments
            .iter()
            .zip(&shown.bodies)
            .map(|(comment, body)| (comment, written(t, body)));
        let first = comments.next();
        let first = first.map(|(comment, body)| said(t, comment, body));
        // Answers hang from the comment they are to.
        let answers = comments.map(|(comment, body)| said(t, comment, body));
        let answers = Column::with_children(answers)
            .push(self.answer(t, picked, thread))
            .spacing(14);
        let hanging = container(answers).padding(Padding::ZERO.left(avatar_size(t) + AVATAR_GAP));
        let on = match &thread.place {
            ThreadPlace::Line(anchor) if beside == Beside::Diff => write::lines_above(anchor),
            _ => None,
        };
        let on = on.map(|on| dim(t, on).size(t.small()));
        let talk = column![on, first, hanging].spacing(14);
        container(column![head, code, container(talk).padding(12)])
            .padding(1)
            .width(Length::Fill)
            .style(style::panel(t))
            .into()
    }
}

const AVATAR_GAP: f32 = 10.0;

/// The widest a note in the diff gets: longer lines are hard to read.
const NOTE_COLUMNS: usize = 110;

/// A comment on lines that goes out with the review, under its line.
fn unsent_line<'a>(t: &'a Tokens, i: usize, line: &'a write::LineDraft) -> Element<'a, Message> {
    let head = row![
        widgets::status_tag(t, "not sent yet".into(), None, t.warning()),
        write::lines_above(&line.comment.anchor).map(|on| dim(t, on).size(t.small())),
        space().width(Length::Fill),
        widgets::text_button(t, "edit", None, Some(Message::EditLine(i))),
        widgets::icon_button(t, "✕", t.dim, "leave it out", Message::DropLine(i)),
    ]
    .spacing(t.char_width())
    .align_y(iced::Alignment::Center);
    container(column![head, plain(t, line.comment.body.clone())].spacing(4))
        .padding(10)
        .width(Length::Fill)
        .style(style::panel(t))
        .into()
}

fn avatar_size(t: &Tokens) -> f32 {
    (t.font_size * 1.8).round()
}

/// The first letter of a name on a color of its own: who speaks is seen
/// before it is read. No picture is loaded for it.
fn avatar<'a>(t: &Tokens, login: &str) -> Element<'a, Message> {
    let letter = login.chars().find(|c| c.is_alphanumeric()).unwrap_or('?');
    let color = t.lane(login.bytes().map(usize::from).sum());
    let size = avatar_size(t);
    let background = style::tint(t.bg, color, 0.25);
    container(
        mono(t, letter.to_uppercase().to_string())
            .font(widgets::title_font(t))
            .size(t.small())
            .color(color),
    )
    .center(size)
    .style(move |_| container::Style {
        background: Some(background.into()),
        border: iced::Border::default().rounded(size / 2.0),
        ..container::Style::default()
    })
    .into()
}

/// One comment: who and when on a line, the words under it.
fn said<'a>(
    t: &'a Tokens,
    comment: &'a Comment,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    let by = row![
        mono(t, comment.author.login.as_str()).font(widgets::title_font(t)),
        age(comment.created_at).map(|age| dim(t, age).size(t.small())),
    ]
    .spacing(t.char_width())
    .align_y(iced::Alignment::Center);
    row![
        avatar(t, &comment.author.login),
        column![by, body].spacing(5).width(Length::Fill),
    ]
    .spacing(AVATAR_GAP)
    .into()
}
