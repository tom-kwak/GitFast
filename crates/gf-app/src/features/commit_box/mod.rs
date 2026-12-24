//! Commit message: a one-line summary (with the 50/72 length guide) and
//! Commit (⌘⏎). `▸ details` on the panel's title line opens a multi-line
//! body for the rest of the message, and with it Amend and ↺ (the last
//! message, to edit); closed, the box is a line or two tall. Each button
//! is enabled only when it can run, the reason on its tooltip.

use iced::widget::{row, space, text_editor, text_input};
use iced::{Element, Length};

use crate::feature::{Cx, Feature, Update};
use crate::theme::style;
use crate::widgets::withhold::withhold;
use crate::widgets::{self, colored};

/// Conventional soft limit for the summary line.
const SUMMARY_SOFT: usize = 50;
/// Hard-ish limit most tools truncate at.
const SUMMARY_HARD: usize = 72;

/// Why committing waits while git has no name and email.
const NO_IDENTITY: &str = "Set your commit name and email";

/// Widget ids, so Enter in the summary moves to the body.
pub const SUMMARY_ID: &str = "gf-commit-summary";
const BODY_ID: &str = "gf-commit-body";

#[derive(Debug, Default)]
pub struct State {
    summary: String,
    body: text_editor::Content,
    committing: bool,
    /// The body, Amend and ↺ are showing (`▾ details`).
    details_open: bool,
    /// git has no name and email to commit as (see
    /// `gf_git::ops::identity`): say so, and offer to set them.
    identity_missing: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Summary(String),
    /// Enter in the summary: continue in the body.
    SummaryDone,
    Body(text_editor::Action),
    /// `▸ details` / `▾ details`: show or hide the body and Amend.
    ToggleDetails,
    /// Put the last commit's message in the fields (to amend it).
    RecallLast,
    /// `amend: false` commits the staged changes; `true` replaces the last
    /// commit with the staged changes and the message (or keeps its message
    /// when the summary is empty).
    Submit {
        amend: bool,
    },
    /// Set the name and email git commits as.
    SetIdentity,
}

#[derive(Debug, Clone)]
pub enum Output {
    /// An empty `message` with `amend` keeps the last commit's message.
    Commit { message: String, amend: bool },
    /// The app loads HEAD's message and calls [`State::set_last_message`].
    LoadHeadMessage,
    /// Ask for the name and email git commits as.
    SetIdentity,
}

/// What the commit box knows about the repository.
#[derive(Debug, Clone, Copy)]
struct Repo {
    staged: usize,
    /// There is a commit to amend (not before the first commit).
    has_head: bool,
}

impl State {
    fn body_text(&self) -> String {
        self.body.text().trim_end().to_owned()
    }

    /// The full message: summary, blank line, body. Empty without a
    /// summary (a body alone is not a message).
    fn message(&self) -> String {
        let summary = self.summary.trim();
        if summary.is_empty() {
            return String::new();
        }
        let body = self.body_text();
        if body.trim().is_empty() {
            summary.to_owned()
        } else {
            format!("{summary}\n\n{body}")
        }
    }

    fn has_message(&self) -> bool {
        !self.summary.trim().is_empty()
    }

    /// Details typed without a summary line.
    fn body_without_summary(&self) -> bool {
        !self.has_message() && !self.body_text().trim().is_empty()
    }

    /// Whether the body and Amend are showing; closed, the box needs only
    /// its own height.
    pub fn details_open(&self) -> bool {
        self.details_open
    }

    /// Show the body and Amend (e.g. for `commit --amend` at the prompt).
    pub fn open_details(&mut self) {
        self.details_open = true;
    }

    /// Lines in the body, counted for the closed `▸ details` label.
    fn body_lines(&self) -> usize {
        let body = self.body_text();
        if body.trim().is_empty() {
            0
        } else {
            body.lines().count()
        }
    }

    /// Fills the fields from a full message (first paragraph = summary).
    /// A body opens the details, so no part of the message is hidden.
    pub fn set_last_message(&mut self, message: Option<String>) {
        let Some(m) = message else { return };
        let (summary, body) = match m.split_once("\n\n") {
            Some((s, b)) => (s, b.trim_start_matches('\n')),
            None => (m.as_str(), ""),
        };
        self.summary = summary.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        self.body = text_editor::Content::with_text(body);
        if !body.trim().is_empty() {
            self.details_open = true;
        }
    }

    /// The fields hold exactly `message` (e.g. put back by an undo).
    pub fn holds(&self, message: &str) -> bool {
        self.message() == message.trim_end()
    }

    /// Nothing typed in either field.
    pub fn is_empty(&self) -> bool {
        !self.has_message() && self.body_text().trim().is_empty()
    }

    /// Called after a successful commit.
    pub fn committed(&mut self) {
        self.summary.clear();
        self.body = text_editor::Content::new();
        self.committing = false;
    }

    pub fn commit_failed(&mut self) {
        self.committing = false;
    }

    pub fn is_committing(&self) -> bool {
        self.committing
    }

    /// Whether git has a name and email to commit as.
    pub fn set_identity_missing(&mut self, missing: bool) {
        self.identity_missing = missing;
    }

    pub fn identity_missing(&self) -> bool {
        self.identity_missing
    }

    /// Why a new commit is not possible right now, if it is not.
    fn commit_blocked(&self, repo: Repo) -> Option<&'static str> {
        if self.committing {
            Some("committing…")
        } else if self.identity_missing {
            Some(NO_IDENTITY)
        } else if repo.staged == 0 {
            Some("no files staged")
        } else if !self.has_message() {
            Some("write a summary line")
        } else {
            None
        }
    }

    /// Why amending is not possible right now, if it is not. Amend works
    /// with staged changes, a new message, or both.
    fn amend_blocked(&self, repo: Repo) -> Option<&'static str> {
        if self.committing {
            Some("committing…")
        } else if self.identity_missing {
            Some(NO_IDENTITY)
        } else if !repo.has_head {
            Some("no commit to amend yet")
        } else if self.body_without_summary() {
            Some("write a summary line for the new message")
        } else if repo.staged == 0 && !self.has_message() {
            Some("stage changes or write a new message to amend")
        } else {
            None
        }
    }

    /// Why the buttons are off, for the line beside them: a tooltip alone
    /// is easy to miss. Left out while a commit runs, and when the author
    /// is missing (the box asks for it above the message).
    fn shown_reason(&self, repo: Repo) -> Option<&'static str> {
        if self.committing || self.identity_missing {
            None
        } else {
            self.commit_blocked(repo)
        }
    }

    fn repo(cx: &Cx<'_>) -> Option<Repo> {
        cx.snapshot.map(|s| Repo {
            staged: s.staged_count(),
            has_head: s.status.head.oid.is_some(),
        })
    }
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Summary(s) => {
                // One line: pasted newlines become spaces.
                self.summary = s.replace(['\r', '\n'], " ");
                Update::none()
            }
            Message::SummaryDone => {
                // Enter goes on to the details, opening them.
                self.details_open = true;
                Update::task(iced::widget::operation::focus(BODY_ID))
            }
            Message::ToggleDetails => {
                self.details_open = !self.details_open;
                if self.details_open {
                    Update::task(iced::widget::operation::focus(BODY_ID))
                } else {
                    Update::none()
                }
            }
            Message::Body(action) => {
                self.body.perform(action);
                Update::none()
            }
            Message::RecallLast => Update::output(Output::LoadHeadMessage),
            Message::SetIdentity => Update::output(Output::SetIdentity),
            Message::Submit { amend } => {
                // The view disables the buttons, but ⌘⏎ can still arrive;
                // git reports what is missing (e.g. nothing staged).
                let blocked = if amend {
                    self.body_without_summary()
                } else {
                    !self.has_message()
                };
                if self.committing || blocked {
                    return Update::none();
                }
                // ⌘⏎ with no name and email: ask for them first.
                if self.identity_missing {
                    return Update::output(Output::SetIdentity);
                }
                self.committing = true;
                Update::output(Output::Commit {
                    message: self.message(),
                    amend,
                })
            }
        }
    }

    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let repo = Self::repo(&cx);

        let len = self.summary.chars().count();
        let len_color = if len > SUMMARY_HARD {
            t.error()
        } else if len > SUMMARY_SOFT {
            t.warning()
        } else {
            t.dim
        };
        let summary = row![
            withhold(
                text_input(&t.action("summary — what changed"), &self.summary)
                    .id(SUMMARY_ID)
                    .on_input(Message::Summary)
                    .on_submit(Message::SummaryDone)
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .padding(t.pad(4.0, 4.0))
                    .style(style::field_input(t))
            ),
            colored(t, format!("{len}/{SUMMARY_SOFT}"), len_color),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);

        let body = self.details_open.then(|| {
            withhold(
                text_editor(&self.body)
                    .id(BODY_ID)
                    .placeholder("Description (optional)")
                    .padding(t.pad(5.0, 4.0))
                    .on_action(Message::Body)
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .height(Length::Fill)
                    .key_binding(|key| {
                        use iced::keyboard::{Key, key::Named};
                        if key.modifiers.command()
                            && matches!(key.key.as_ref(), Key::Named(Named::Enter))
                        {
                            Some(text_editor::Binding::Custom(Message::Submit {
                                amend: false,
                            }))
                        } else {
                            text_editor::Binding::from_key_press(key)
                        }
                    })
                    .style(style::text_area(t)),
            )
        });

        let loading = Some("loading…");
        let staging = cx.staging.then_some("updating staged changes…");
        let commit_blocked = staging.or_else(|| repo.map_or(loading, |r| self.commit_blocked(r)));
        let amend_blocked = staging.or_else(|| repo.map_or(loading, |r| self.amend_blocked(r)));
        let has_head = repo.is_some_and(|r| r.has_head);
        let staged = repo.map_or(0, |r| r.staged);

        let action = |label: &str, key: Option<&str>, on: Option<Message>, tip: String| {
            widgets::tip(t, widgets::text_button(t, label, key, on), tip)
        };
        // Closed with a body written, say so: it still goes into the commit.
        let lines = self.body_lines();
        let details = action(
            &match (self.details_open, lines) {
                (true, _) => "▾ details".to_owned(),
                // Amend is in there too: say so.
                (false, 0) if has_head => "▸ details & amend".to_owned(),
                (false, 0) => "▸ details".to_owned(),
                (false, 1) => "▸ details · 1 line".to_owned(),
                (false, n) => format!("▸ details · {n} lines"),
            },
            None,
            Some(Message::ToggleDetails),
            if self.details_open {
                "hide the details and Amend"
            } else {
                "write details, or amend the last commit"
            }
            .to_owned(),
        );
        let amend = self.details_open.then(|| {
            row![
                widgets::icon_button(
                    t,
                    "↺",
                    if has_head { t.accent() } else { t.dim },
                    "fill in the last commit's message (to amend it)",
                    Message::RecallLast,
                ),
                action(
                    "Amend",
                    None,
                    amend_blocked
                        .is_none()
                        .then_some(Message::Submit { amend: true }),
                    amend_blocked.map_or_else(
                        || {
                            if self.has_message() {
                                "replace the last commit: staged changes + this message".to_owned()
                            } else {
                                "add the staged changes to the last commit, keeping its message"
                                    .to_owned()
                            }
                        },
                        str::to_owned,
                    ),
                ),
            ]
            .spacing(4)
            .align_y(iced::Alignment::Center)
        });
        let reason = repo.and_then(|r| self.shown_reason(r)).unwrap_or_default();
        let reason = widgets::dim(t, reason).wrapping(iced::widget::text::Wrapping::None);
        // Beside Amend there is no room: a line of its own, there even when
        // empty so that typing moves nothing.
        let (above, beside): (Option<Element<'_, Message>>, Element<'_, Message>) =
            if self.details_open {
                (Some(reason.into()), space().width(Length::Fill).into())
            } else {
                let beside = iced::widget::container(reason)
                    .width(Length::Fill)
                    .clip(true);
                (None, beside.into())
            };
        let buttons = row![beside]
            .extend(amend.map(Element::from))
            .push(widgets::tip(
                t,
                widgets::primary_button(
                    t,
                    // Only staged changes go into the commit: say how many.
                    &match staged {
                        0 => "Commit".to_owned(),
                        1 => "Commit 1 file".to_owned(),
                        n => format!("Commit {n} files"),
                    },
                    None,
                    commit_blocked
                        .is_none()
                        .then_some(Message::Submit { amend: false }),
                ),
                commit_blocked.map_or_else(
                    || "create a new commit from the staged changes · ⌘⏎".to_owned(),
                    str::to_owned,
                ),
            ))
            .spacing(4)
            .align_y(iced::Alignment::Center);

        // Before the first commit fails for want of a name and email.
        let identity = self.identity_missing.then(|| {
            iced::widget::column![
                colored(t, "⚠ Commit author required", t.warning()),
                widgets::text_button(t, "Set name & email", None, Some(Message::SetIdentity)),
            ]
            .spacing(2)
            .into()
        });
        let content = iced::widget::Column::new()
            .extend(identity)
            .push(summary)
            .extend(body)
            .extend(above)
            .push(buttons)
            .spacing(4);
        if self.details_open {
            widgets::panel_with_action(t, "COMMIT".into(), details, content)
        } else {
            widgets::panel_fit_with_action(t, "COMMIT".into(), details, content)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(summary: &str) -> State {
        State {
            summary: summary.to_owned(),
            ..State::default()
        }
    }

    const REPO: Repo = Repo {
        staged: 1,
        has_head: true,
    };

    #[test]
    fn commit_and_amend_wait_for_a_name_and_email() {
        let mut state = typed("msg");
        state.set_identity_missing(true);
        assert_eq!(state.commit_blocked(REPO), Some(NO_IDENTITY));
        assert_eq!(state.amend_blocked(REPO), Some(NO_IDENTITY));
        assert_eq!(state.shown_reason(REPO), None, "the box asks for it");
        state.set_identity_missing(false);
        assert_eq!(state.commit_blocked(REPO), None);
    }

    #[test]
    fn commit_needs_staged_changes_and_a_summary() {
        let nothing = Repo { staged: 0, ..REPO };
        assert!(typed("msg").commit_blocked(nothing).is_some());
        assert!(typed("  ").commit_blocked(REPO).is_some());
        assert_eq!(typed("msg").commit_blocked(REPO), None);
        assert_eq!(typed("msg").shown_reason(nothing), Some("no files staged"));
        assert_eq!(typed("").shown_reason(REPO), Some("write a summary line"));
        assert_eq!(typed("msg").shown_reason(REPO), None);
    }

    #[test]
    fn amend_needs_a_commit_and_something_to_change() {
        let nothing = Repo { staged: 0, ..REPO };
        assert_eq!(typed("new msg").amend_blocked(nothing), None);
        assert_eq!(typed("").amend_blocked(REPO), None);
        assert!(typed("").amend_blocked(nothing).is_some());
        let unborn = Repo {
            has_head: false,
            ..REPO
        };
        assert!(typed("msg").amend_blocked(unborn).is_some());
        // Details without a summary would be dropped: ask for a summary.
        let mut body_only = typed("");
        body_only.body = text_editor::Content::with_text("why");
        assert!(body_only.amend_blocked(REPO).is_some());
    }

    #[test]
    fn message_is_summary_blank_line_body() {
        let mut s = typed("  feat: x  ");
        assert_eq!(s.message(), "feat: x");
        s.body = text_editor::Content::with_text("because y\n\nmore\n");
        assert_eq!(s.message(), "feat: x\n\nbecause y\n\nmore");
        // Pasting several lines into the summary keeps it one line.
        let _ = s.update(Message::Summary("a\nb".into()));
        assert_eq!(s.summary, "a b");
    }

    #[test]
    fn submit_emits_once_until_done() {
        let mut s = typed("feat: x");
        assert!(matches!(
            s.update(Message::Submit { amend: false }).output,
            Some(Output::Commit { amend: false, .. })
        ));
        assert!(
            s.update(Message::Submit { amend: true }).output.is_none(),
            "no double commit"
        );
        s.committed();
        assert!(s.message().is_empty());
        // An empty summary amends keeping the last message; it never commits.
        assert!(s.update(Message::Submit { amend: false }).output.is_none());
        assert!(matches!(
            s.update(Message::Submit { amend: true }).output,
            Some(Output::Commit { amend: true, ref message }) if message.is_empty()
        ));
    }

    #[test]
    fn details_open_and_close_and_enter_opens_them() {
        let mut s = typed("feat: x");
        assert!(!s.details_open(), "closed by default");
        let _ = s.update(Message::ToggleDetails);
        assert!(s.details_open());
        let _ = s.update(Message::ToggleDetails);
        assert!(!s.details_open());
        // Enter in the summary goes on to the body, opening it.
        let _ = s.update(Message::SummaryDone);
        assert!(s.details_open());
    }

    #[test]
    fn closed_details_count_the_lines_still_committed() {
        let mut s = typed("feat: x");
        assert_eq!(s.body_lines(), 0);
        s.body = text_editor::Content::with_text("  \n");
        assert_eq!(s.body_lines(), 0, "blank is nothing");
        s.body = text_editor::Content::with_text("why\n\nmore\n");
        assert_eq!(s.body_lines(), 3);
        // Closing hides the body but keeps it in the message.
        assert_eq!(s.message(), "feat: x\n\nwhy\n\nmore");
    }

    #[test]
    fn a_recalled_body_opens_the_details() {
        let mut s = State::default();
        s.set_last_message(Some("summary only".into()));
        assert!(!s.details_open(), "nothing to show");
        s.set_last_message(Some("summary\n\nbody".into()));
        assert!(s.details_open());
    }

    #[test]
    fn last_message_fills_summary_and_body() {
        let mut s = typed("draft");
        assert!(matches!(
            s.update(Message::RecallLast).output,
            Some(Output::LoadHeadMessage)
        ));
        s.set_last_message(Some("previous\nsummary\n\nthe details".into()));
        assert_eq!(s.summary, "previous summary");
        assert_eq!(s.body_text(), "the details");
        assert_eq!(s.message(), "previous summary\n\nthe details");
    }
}
