//! What the list and the picked request look like.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_hosting::model::{
    AutoMergeState, Blocker, ChangeDetail, ChangeScope, ChangeState, ChangeSummary, Check,
    CheckState, HeadRepo, Importance, Mergeability, Resolution, ReviewState, ThreadPlace, User,
};
use iced::widget::text::Wrapping;
use iced::widget::{Column, button, column, container, markdown, row, space, text_input};
use iced::{Color, Element, Length, Padding};

use super::{
    BODY_ID, ConnectError, Connection, LIST_ID, Load, Message, Picked, SEARCH_ID, Section,
    ShownThread, State,
};
use crate::feature::Cx;
use crate::theme::{Tokens, style};
use crate::widgets::virtual_list::virtual_list;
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
        widgets::panel_with_action(t, title, reload, self.list_body(t))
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
        let search = text_input("search…  ⏎", &self.search)
            .id(SEARCH_ID)
            .on_input(Message::Search)
            .on_submit(Message::SearchNow)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .padding(t.pad(3.0, 5.0))
            .style(style::field_input(t));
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
        let about = [
            Some(summary.author.login.clone()),
            summary.branches.as_ref().map(|b| b.head.clone()),
            age(summary.updated_at),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let first = row![
            widgets::code(t, format!("{sigil}{}", summary.number))
                .color(t.dim)
                .wrapping(Wrapping::None),
            mono(t, summary.title.as_str()).wrapping(Wrapping::None),
        ]
        .spacing(t.char_width());
        // Open is what the list usually shows: only the others are told.
        let tag =
            (summary.draft || summary.state != ChangeState::Open).then(|| state_tag(t, summary));
        let second = row![tag, dim(t, about).size(t.small()).wrapping(Wrapping::None),]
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
                    .then(|| picked.detail().and_then(|d| standing(t, d)))
                    .flatten(),
                checks_line(t, picked),
            ]
            .spacing(t.char_width() * 1.5)
            .align_y(iced::Alignment::Center)
            .wrap()
        });
        let ready = picked.detail().is_some();
        let when = |message| ready.then_some(message);
        let actions = row![
            widgets::tip(
                t,
                widgets::text_button(t, "checkout", Some("o"), when(Message::CheckOut)),
                "switch to its branch here".into(),
            ),
            widgets::tip(
                t,
                widgets::text_button(t, "new worktree…", Some("w"), when(Message::NewWorktree)),
                "check it out in its own folder".into(),
            ),
            widgets::tip(
                t,
                widgets::text_button(t, "view in browser", Some("v"), Some(Message::OpenPage)),
                "open its page on the server".into(),
            ),
        ]
        .spacing(4)
        .wrap();
        let sections = Section::ALL.into_iter().zip(1..).map(|(section, key)| {
            let label = t.action(section.label());
            let tab = choice(t, label, self.section == section, Message::Section(section));
            widgets::tip(t, tab, format!("{}  {key}", section.label()))
        });
        let stale = picked.stale.as_ref().map(|error| failure(t, error));
        let lines = column![title, about, stale, actions, row(sections).spacing(2)].spacing(6);
        Some(
            container(lines)
                .padding(t.look.panel_padding)
                .width(Length::Fill)
                .style(style::panel(t))
                .into(),
        )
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
            Section::Overview => framed(t, scrolled(t, overview(t, picked, detail))),
            Section::Checks => framed(t, checks(t, picked)),
            Section::Discussion => framed(t, self.discussion(t, picked)),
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

    fn discussion<'a>(&'a self, t: &'a Tokens, picked: &'a Picked) -> Element<'a, Message> {
        let threads = match &picked.threads {
            Load::Idle | Load::Loading => return widgets::empty_hint(t, "loading…"),
            Load::Failed(error) => {
                let again = Some(Message::Section(Section::Discussion));
                return notice(
                    t,
                    error_text(error),
                    widgets::text_button(t, "try again", None, again),
                );
            }
            Load::Ready(threads) if threads.is_empty() => {
                return widgets::empty_hint(t, "no comments yet");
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
            .map(|thread| self::thread(t, thread));
        scrolled(
            t,
            column![earlier, Column::with_children(shown).spacing(12)].spacing(8),
        )
    }
}

fn framed<'a>(t: &'a Tokens, content: Element<'a, Message>) -> Element<'a, Message> {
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

/// Whether it can be merged, or what is in the way.
fn standing<'a>(t: &'a Tokens, detail: &ChangeDetail) -> Option<Element<'a, Message>> {
    if detail.auto_merge == AutoMergeState::On {
        return Some(colored(t, "merges once it is ready", t.accent()).into());
    }
    let (text, color) = match &detail.mergeability {
        Mergeability::Ready => ("ready to merge".to_owned(), t.added()),
        Mergeability::Checking | Mergeability::Blocked(Blocker::NotOpen) => return None,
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

/// `✓ checks passed`, once they are known and there are any.
fn checks_line<'a>(t: &'a Tokens, picked: &Picked) -> Option<Element<'a, Message>> {
    let Load::Ready(report) = &picked.checks else {
        return None;
    };
    let (mark, word, color) = check_look(t, report.state?);
    let line = row![
        widgets::glyph(t, mark, color),
        colored(t, format!("checks {word}"), color),
    ];
    Some(line.spacing(4).align_y(iced::Alignment::Center).into())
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
    column![Column::with_children(facts).spacing(4), body]
        .spacing(12)
        .into()
}

/// Markdown in the app's fonts and colors.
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

/// iced draws code blocks and images on black whatever the theme is.
struct Viewer<'a> {
    t: &'a Tokens,
}

impl<'a> markdown::Viewer<'a, Message> for Viewer<'a> {
    fn on_link_click(url: markdown::Uri) -> Message {
        Message::Link(url)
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
        let code = widgets::code(self.t, code.trim_end())
            .size(settings.code_size)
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

fn checks<'a>(t: &'a Tokens, picked: &'a Picked) -> Element<'a, Message> {
    match &picked.checks {
        Load::Idle | Load::Loading => widgets::empty_hint(t, "loading…"),
        Load::Failed(error) => failure(t, error),
        Load::Ready(report) if report.checks.is_empty() => {
            widgets::empty_hint(t, "no checks ran for its latest commit")
        }
        Load::Ready(report) => {
            let rows = report.checks.iter().map(|check| check_row(t, check));
            scrolled(t, Column::with_children(rows).spacing(2))
        }
    }
}

fn check_row<'a>(t: &'a Tokens, check: &'a Check) -> Element<'a, Message> {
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
    match &check.web_url {
        Some(url) => widgets::tip(
            t,
            widgets::list_row(t, line, false, Message::Link(url.clone())),
            "open it in the browser".into(),
        ),
        None => container(line).padding(t.pad(1.0, 6.0)).into(),
    }
}

fn thread<'a>(t: &'a Tokens, shown: &'a ShownThread) -> Element<'a, Message> {
    let thread = &shown.thread;
    let place = match &thread.place {
        ThreadPlace::Change => None,
        ThreadPlace::Line(anchor) => {
            use gf_hosting::model::DiffLine::{Added, Context, Removed};
            let line = match anchor.line {
                Added { new } | Context { new, .. } => format!("{}:{new}", anchor.new_path),
                Removed { old } => format!("{}:{old} (removed)", anchor.old_path),
            };
            Some(line)
        }
        ThreadPlace::File { path, outdated } => Some(if *outdated {
            format!("{path} (outdated)")
        } else {
            path.clone()
        }),
    };
    let resolution = match thread.resolution {
        Resolution::None => None,
        Resolution::Open => Some(widgets::status_tag(t, "open".into(), None, t.warning())),
        Resolution::Resolved => Some(widgets::status_tag(t, "resolved".into(), None, t.added())),
    };
    let head = (place.is_some() || resolution.is_some()).then(|| {
        row![place.map(|place| widgets::code(t, place)), resolution]
            .spacing(t.char_width())
            .align_y(iced::Alignment::Center)
    });
    let comments =
        thread
            .comments
            .iter()
            .zip(&shown.bodies)
            .enumerate()
            .map(|(i, (comment, body))| {
                let when =
                    age(comment.created_at).map_or_else(String::new, |age| format!(" · {age}"));
                let by = row![
                    mono(t, comment.author.login.as_str()),
                    dim(t, when).size(t.small()),
                ]
                .align_y(iced::Alignment::Center);
                // Answers are set in under what they answer.
                let indent = if i == 0 { 0.0 } else { t.cols(3) };
                container(column![by, written(t, body)].spacing(2))
                    .padding(Padding::ZERO.left(indent))
                    .into()
            });
    container(column![head, Column::with_children(comments).spacing(8)].spacing(6))
        .padding(t.pad(6.0, 8.0))
        .width(Length::Fill)
        .style(style::inset(t))
        .into()
}
