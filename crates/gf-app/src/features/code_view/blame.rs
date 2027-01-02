//! Blame beside the file (`blame` in a file's menu, ⌥⌘B or the header's
//! Blame in the window): who last changed each line, in a column left of the
//! line numbers. Lines from one commit form a block, named once.
//!
//! ```text
//! c956bdc Kim Jihoon   2023-11-15   12  fn main() {
//! │                                 13      run();
//! not committed yet                 14  }
//! ```
//!
//! - Shown and hidden without leaving the file: the scroll position, the
//!   selection and the file's search stay.
//! - Run once, on first showing, then kept for this opening of the file.
//! - Clicking a committed line closes the viewer and finds the commit in
//!   the history; hovering says who wrote it and when.
//! - The working tree file and revisions only: not the staged version
//!   (git blames no index) nor a comparison of changes. Not in the Files
//!   tab either: it is for reading and editing.

use crate::theme::space;
use std::sync::Arc;

use gf_core::model::Oid;
use gf_git::{BlameLine, FileVersion, Repository};
use iced::widget::text::Wrapping;
use iced::widget::{container, row};
use iced::{Element, Length, Padding, Task};

use super::{Message, Output, Place, State};
use crate::feature::Update;
use crate::theme::Tokens;
use crate::widgets::{self, colored, dim, format};

/// Columns of the commit column ([`info`]).
const INFO_COLUMNS: usize = 34;
/// Columns of the blame column: the commit column and a gap each side.
pub(super) const BLAME_COLS: usize = INFO_COLUMNS + 2;

/// Side padding of `widgets::list_row_flush`.
const ROW_BUTTON_PADDING: f32 = 6.0;

/// The blame of the open file, kept while the viewer stays open.
#[derive(Debug, Default)]
pub(super) struct Blame {
    shown: bool,
    loading: bool,
    lines: Option<Result<Arc<Vec<BlameLine>>, String>>,
}

/// Lane-palette index for a commit, so neighbouring blocks differ in color.
fn color_index(id: &Oid) -> usize {
    usize::from(id.as_str().as_bytes().first().copied().unwrap_or(0))
}

/// What hovering a committed line shows: the commit, who wrote it and when.
///
/// ```text
/// c956bdc · main 700
/// Kim Jihoon <jihoon@example.com>
/// 2023-11-15 09:53 · 2y ago
/// ```
fn hover(l: &BlameLine, now: i64) -> String {
    let who = if l.author_email.is_empty() {
        l.author.clone()
    } else {
        format!("{} <{}>", l.author, l.author_email)
    };
    let ago = u64::try_from(now - l.time.seconds).map_or_else(
        |_| "in the future".to_owned(),
        |s| match format::age(std::time::Duration::from_secs(s)).as_str() {
            "now" => "just now".to_owned(),
            a => format!("{a} ago"),
        },
    );
    format!(
        "{} · {}\n{who}\n{} · {ago}",
        l.commit.short(),
        l.summary,
        format::datetime(l.time)
    )
}

/// Seconds since the epoch, for [`hover`]'s "2y ago".
pub(super) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The commit column of line `i`: the commit, author and date on the
/// first line of a block of lines from one commit, a bar in the commit's
/// color below it; "not committed yet" for local changes.
fn info<'a, M: 'a>(t: &Tokens, lines: &'a [BlameLine], i: usize) -> Element<'a, M> {
    let l = &lines[i];
    let first_of_block = i == 0 || lines[i - 1].commit != l.commit;
    if first_of_block && l.commit.is_null() {
        dim(t, "not committed yet").into()
    } else if first_of_block {
        row![
            widgets::code(t, l.commit.short()).color(t.lane(color_index(&l.commit))),
            dim(t, format::truncate_columns(&l.author, 12))
                .wrapping(Wrapping::None)
                .width(Length::Fixed(t.cols(12))),
            dim(
                t,
                format::datetime(l.time)
                    .chars()
                    .take(10)
                    .collect::<String>()
            )
            .wrapping(Wrapping::None)
            .width(Length::Fixed(t.cols(10))),
        ]
        .spacing(space::S)
        .into()
    } else {
        colored(t, "│", t.lane(color_index(&l.commit))).into()
    }
}

impl State {
    /// The file can be blamed: a text file from the working tree or a
    /// revision, not a comparison, in the viewer's own window.
    pub fn can_blame(&self) -> bool {
        self.place == Place::Window
            && self.comparison_labels.is_none()
            && !matches!(self.version, FileVersion::Index)
            && self.has_text()
    }

    /// Opened for its blame: it runs once the file is loaded. That of a
    /// drawing is beside its text.
    pub fn show_blame(&mut self) {
        self.blame.shown = true;
        self.source = true;
    }

    pub fn blame_shown(&self) -> bool {
        self.blame.shown
    }

    /// Runs git blame on the file the viewer shows (asked for by
    /// [`Output::LoadBlame`]).
    pub fn load_blame(&self, repo: Repository) -> Task<Message> {
        let request = self.request;
        let path = self.path.clone();
        let rev = match &self.version {
            FileVersion::Revision(rev) => Some(rev.clone()),
            FileVersion::WorkTree | FileVersion::Index => None,
        };
        Task::perform(
            async move {
                repo.blame(&path, rev.as_deref())
                    .await
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            },
            move |result| Message::BlameLoaded(request, result),
        )
    }

    pub(super) fn toggle_blame(&mut self) -> Update<Message, Output> {
        if !self.can_blame() || self.editing() {
            return Update::none();
        }
        self.blame.shown = !self.blame.shown;
        if self.blame.shown && self.blame.lines.is_none() && !self.blame.loading {
            self.blame.loading = true;
            return Update::output(Output::LoadBlame);
        }
        Update::none()
    }

    /// The file was read again: its old blame goes, and whether it is shown
    /// and has to be run for the new text.
    pub(super) fn blame_again(&mut self) -> bool {
        let shown = self.blame.shown && self.can_blame();
        self.blame = Blame {
            shown,
            loading: shown,
            lines: None,
        };
        shown
    }

    pub(super) fn blame_loaded(&mut self, result: Result<Arc<Vec<BlameLine>>, String>) {
        self.blame.loading = false;
        let lines = self.code().map_or(0, |code| code.lines.len());
        self.blame.lines = Some(result.and_then(|blame| {
            // Blamed after the viewer read the file: the lines would not
            // be the ones on screen.
            if blame.len() == lines {
                Ok(blame)
            } else {
                Err("the file changed since it was opened: reopen it to blame".into())
            }
        }));
    }

    /// The commits of the shown blame, by line.
    #[cfg(test)]
    pub fn blamed_commits(&self) -> Option<Vec<Oid>> {
        self.shown_blame()
            .map(|lines| lines.iter().map(|l| l.commit.clone()).collect())
    }

    /// The blame to draw beside the lines, when shown and loaded.
    pub fn shown_blame(&self) -> Option<&[BlameLine]> {
        match &self.blame.lines {
            Some(Ok(lines)) if self.blame.shown => Some(lines),
            _ => None,
        }
    }

    /// What the blame is doing, or what can be done with it.
    pub(super) fn blame_status<'a>(&'a self, t: &Tokens) -> Option<Element<'a, Message>> {
        if !self.blame.shown {
            return None;
        }
        match &self.blame.lines {
            _ if self.blame.loading => Some(dim(t, "running blame…").into()),
            // In the same place, so the lines do not move when it is done.
            Some(Ok(_)) => Some(dim(t, "click a commit to find it in the history").into()),
            Some(Err(error)) => Some(colored(t, format!("blame: {error}"), t.error()).into()),
            None => None,
        }
    }

    /// The header's Blame toggle.
    pub(super) fn blame_button<'a>(&self, t: &'a Tokens) -> Element<'a, Message> {
        let (color, hint) = if self.blame.shown {
            (t.accent(), "Hide blame")
        } else {
            (t.dim, "Show who last changed each line")
        };
        widgets::tip(
            t,
            widgets::ghost_button_with_color(
                t,
                "Blame",
                Some("⌥⌘B"),
                color,
                Some(Message::ToggleBlame),
            ),
            hint.into(),
        )
    }
}

/// The blame column of file line `index`.
pub(super) fn cell<'a>(
    t: &'a Tokens,
    blame: &'a [BlameLine],
    index: usize,
    now: i64,
) -> Element<'a, Message> {
    let width = Length::Fixed(t.cols(BLAME_COLS));
    let Some(line) = blame.get(index) else {
        return iced::widget::space().width(width).into();
    };
    let info = container(info(t, blame, index))
        .padding(Padding::from([0.0, t.char_width()]))
        .height(Length::Fill)
        .align_y(iced::Alignment::Center);
    if line.commit.is_null() {
        // Lined up with the committed lines, inside their row buttons.
        return container(info)
            .padding(Padding::from([0.0, ROW_BUTTON_PADDING]))
            .width(width)
            .into();
    }
    let commit: Oid = line.commit.clone();
    let row = widgets::list_row_flush(t, info, false, Message::BlameSelect(commit));
    container(widgets::tip_at_cursor(t, row, hover(line, now)))
        .width(width)
        .into()
}

#[cfg(test)]
mod tests {
    use super::super::tests::state;
    use super::super::{Document, Message, Output};
    use super::*;
    use crate::feature::Feature;

    fn blamed(lines: usize) -> Arc<Vec<BlameLine>> {
        Arc::new(
            (1..=lines)
                .map(|line| BlameLine {
                    commit: "c956bdcabe00fc3430c440c570037b38a77d8676"
                        .parse()
                        .expect("oid"),
                    line: u32::try_from(line).expect("small"),
                    content: format!("line {line}"),
                    author: "Kim".into(),
                    author_email: String::new(),
                    time: gf_core::model::Timestamp {
                        seconds: 0,
                        offset_minutes: 0,
                    },
                    summary: "init".into(),
                })
                .collect(),
        )
    }

    fn loaded(text: &str) -> State {
        let mut state = state();
        let document = Document::from_bytes(&state.path, text.as_bytes().to_vec());
        let _ = state.update(Message::Loaded(2, Ok(Arc::new(document))));
        state
    }

    #[test]
    fn a_file_opened_for_its_blame_runs_it_once_loaded() {
        let mut state = state();
        state.show_blame();
        let text = |state: &State| Document::from_bytes(&state.path, b"a\n".to_vec());
        let document = Arc::new(text(&state));
        assert!(matches!(
            state.update(Message::Loaded(2, Ok(document))).output,
            Some(Output::LoadBlame)
        ));
        let _ = state.update(Message::BlameLoaded(2, Ok(blamed(1))));
        assert_eq!(state.shown_blame().map(<[_]>::len), Some(1));

        // Nothing to blame: it says why there is no text, not more.
        let mut binary = super::super::tests::state();
        binary.show_blame();
        let loaded = binary.update(Message::Loaded(2, Ok(Arc::new(Document::Binary))));
        assert!(loaded.output.is_none() && !binary.blame_shown());
    }

    fn line(author: &str, email: &str, seconds: i64) -> BlameLine {
        BlameLine {
            commit: "c956bdcabe00fc3430c440c570037b38a77d8676"
                .parse()
                .expect("oid"),
            line: 1,
            content: String::new(),
            author: author.into(),
            author_email: email.into(),
            time: gf_core::model::Timestamp {
                seconds,
                offset_minutes: 0,
            },
            summary: "main 700".into(),
        }
    }

    #[test]
    fn hover_says_the_commit_who_and_when() {
        let at = 1_700_000_000; // 2023-11-14 22:13 UTC
        let year = 365 * 86_400;
        assert_eq!(
            hover(
                &line("Kim Jihoon", "jihoon@example.com", at),
                at + 2 * year + 86_400
            ),
            "c956bdc · main 700\nKim Jihoon <jihoon@example.com>\n2023-11-14 22:13 · 2y ago"
        );
        let h = hover(&line("Kim", "", at), at + 3);
        assert!(h.contains("\nKim\n"), "no empty <>: {h}");
        assert!(h.ends_with("just now"), "{h}");
        assert!(
            hover(&line("Kim", "", at), at - 60).ends_with("in the future"),
            "clock skew"
        );
    }

    #[test]
    fn blame_runs_once_and_toggles_without_running_again() {
        let mut state = loaded("line 1\nline 2\n");
        assert!(state.can_blame());
        assert!(matches!(
            state.update(Message::ToggleBlame).output,
            Some(Output::LoadBlame)
        ));
        assert!(state.blame_shown());
        // A second press while it runs hides it without asking again.
        assert!(state.update(Message::ToggleBlame).output.is_none());
        assert!(!state.blame_shown());
        assert!(state.update(Message::ToggleBlame).output.is_none());
        let _ = state.update(Message::BlameLoaded(2, Ok(blamed(2))));
        assert_eq!(state.shown_blame().map(<[_]>::len), Some(2));

        let _ = state.update(Message::ToggleBlame);
        assert!(state.shown_blame().is_none());
        assert!(state.update(Message::ToggleBlame).output.is_none(), "kept");
        assert_eq!(state.shown_blame().map(<[_]>::len), Some(2));
    }

    #[test]
    fn an_older_opening_or_a_changed_file_is_not_drawn() {
        let mut state = loaded("line 1\nline 2\n");
        let _ = state.update(Message::ToggleBlame);
        let _ = state.update(Message::BlameLoaded(1, Ok(blamed(2))));
        assert!(state.shown_blame().is_none(), "another opening's blame");
        let _ = state.update(Message::BlameLoaded(2, Ok(blamed(3))));
        assert!(state.shown_blame().is_none());
        assert!(matches!(
            &state.blame.lines,
            Some(Err(e)) if e.contains("changed since it was opened")
        ));
    }

    #[test]
    fn the_staged_version_and_binary_files_cannot_be_blamed() {
        let mut state = loaded("a\n");
        state.version = FileVersion::Index;
        assert!(!state.can_blame());
        assert!(state.update(Message::ToggleBlame).output.is_none());
        assert!(!state.blame_shown());

        let mut binary = super::super::tests::state();
        let _ = binary.update(Message::Loaded(2, Ok(Arc::new(Document::Binary))));
        assert!(!binary.can_blame());
    }

    #[test]
    fn a_committed_line_finds_its_commit() {
        let mut state = loaded("a\n");
        let oid: Oid = "c956bdcabe00fc3430c440c570037b38a77d8676"
            .parse()
            .expect("oid");
        assert!(matches!(
            state.update(Message::BlameSelect(oid.clone())).output,
            Some(Output::ShowCommit(found)) if found == oid
        ));
    }
}
