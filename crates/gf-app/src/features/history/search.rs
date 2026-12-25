//! The search box and result list shown in the History panel.
//!
//! One field finds commits and files' histories. The two lookups answer at
//! different times, so each [`Section`] has its own progress, and the
//! highlight names a result ([`Row`]) rather than a place in the list: rows
//! that arrive above it do not move it to something else. The owner turns a
//! row into what it found and draws it.

use iced::widget::{button, column, container, row, text_input};
use iced::{Element, Length, Task};

use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::virtual_list::{ScrollPos, virtual_list};
use crate::widgets::{self, dim, withhold::withhold};

pub const INPUT_ID: &str = "gf-history-search";
pub const LIST_ID: &str = "gf-history-search-results";

/// Rows a section shows while the other one has results too. The files stay
/// in reach under a long list of commits.
const COMMITS_SHOWN: usize = 10;
const FILES_SHOWN: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Commits,
    Files,
}

impl Section {
    fn other(self) -> Self {
        match self {
            Self::Commits => Self::Files,
            Self::Files => Self::Commits,
        }
    }

    fn item(self, index: usize) -> Row {
        match self {
            Self::Commits => Row::Commit(index),
            Self::Files => Row::File(index),
        }
    }

    fn cap(self) -> usize {
        match self {
            Self::Commits => COMMITS_SHOWN,
            Self::Files => FILES_SHOWN,
        }
    }
}

/// A line of the list. The numbers index the section's own results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Header(Section),
    Commit(usize),
    /// The matching line of that commit's message body.
    Excerpt(usize),
    File(usize),
    /// Shows the rest of the section.
    More(Section),
    /// Why the section has no results; tries again after a failure.
    Notice(Section),
}

impl Row {
    fn section(self) -> Section {
        match self {
            Self::Commit(_) | Self::Excerpt(_) => Section::Commits,
            Self::File(_) => Section::Files,
            Self::Header(section) | Self::More(section) | Self::Notice(section) => section,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    QueryChanged(String),
    Retry(Section),
    Activate(Row),
    Dismiss,
    Scrolled(ScrollPos),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The lookup for the current query runs. Rows of the one before stay
    /// on screen (not pickable), so typing does not flash.
    #[default]
    Pending,
    Ready,
    Failed,
}

#[derive(Debug, Default)]
struct Group {
    phase: Phase,
    count: usize,
    expanded: bool,
}

impl Group {
    /// How many results are listed when at most `cap` should be. One left
    /// over is listed: `1 more` would take the same line.
    fn shown(&self, cap: Option<usize>) -> usize {
        match cap {
            Some(cap) if !self.expanded && self.count > cap + 1 => cap,
            _ => self.count,
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    query: String,
    commits: Group,
    files: Group,
    /// Which commits have an [`Row::Excerpt`].
    excerpts: Vec<bool>,
    /// The list as drawn, rebuilt when results change.
    rows: Vec<Row>,
    selected: Option<Row>,
    /// The user put the highlight where it is: late results leave it there.
    chosen: bool,
    /// Nothing has arrived for the current query yet.
    unanswered: bool,
    scroll: ScrollPos,
    pub composing: bool,
}

impl State {
    pub fn query(&self) -> &str {
        &self.query
    }

    fn is_blank(&self) -> bool {
        self.query.trim().is_empty()
    }

    fn group(&self, section: Section) -> &Group {
        match section {
            Section::Commits => &self.commits,
            Section::Files => &self.files,
        }
    }

    fn group_mut(&mut self, section: Section) -> &mut Group {
        match section {
            Section::Commits => &mut self.commits,
            Section::Files => &mut self.files,
        }
    }

    /// Forgets the results but not the query, to search another range.
    pub fn reset_results(&mut self) {
        let query = std::mem::take(&mut self.query);
        *self = Self {
            query,
            unanswered: true,
            ..Self::default()
        };
        self.rebuild();
    }

    pub fn query_changed(&mut self, query: String) {
        self.query = query;
        self.unanswered = true;
        self.chosen = false;
        for section in [Section::Commits, Section::Files] {
            let group = self.group_mut(section);
            group.phase = Phase::Pending;
            group.expanded = false;
        }
        if self.is_blank() {
            self.commits = Group::default();
            self.files = Group::default();
            self.excerpts.clear();
        }
        self.rebuild();
    }

    /// Commits found, best first; `excerpts` tells which show a body line.
    pub fn commits_found(&mut self, excerpts: Vec<bool>) {
        self.commits.count = excerpts.len();
        self.excerpts = excerpts;
        self.commits.phase = Phase::Ready;
        self.rebuild();
    }

    pub fn files_found(&mut self, count: usize) {
        self.files.count = count;
        self.files.phase = Phase::Ready;
        self.rebuild();
    }

    pub fn failed(&mut self, section: Section) {
        let group = self.group_mut(section);
        group.count = 0;
        group.phase = Phase::Failed;
        self.rebuild();
    }

    /// The section is looked up again.
    pub fn pending(&mut self, section: Section) {
        self.group_mut(section).phase = Phase::Pending;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        if self.is_blank() {
            self.selected = None;
            return;
        }
        for section in [Section::Commits, Section::Files] {
            self.rows.push(Row::Header(section));
            let cap = (self.group(section.other()).count > 0).then(|| section.cap());
            // The highlight stays listed when the other results arrive.
            if let (Some(cap), Some(Row::Commit(i) | Row::File(i))) = (cap, self.selected)
                && self.chosen
                && self.selected == Some(section.item(i))
                && i >= cap
            {
                self.group_mut(section).expanded = true;
            }
            let group = self.group(section);
            let (count, shown) = (group.count, group.shown(cap));
            if count == 0 {
                self.rows.push(Row::Notice(section));
                continue;
            }
            for i in 0..shown {
                self.rows.push(section.item(i));
                if section == Section::Commits && self.excerpts.get(i) == Some(&true) {
                    self.rows.push(Row::Excerpt(i));
                }
            }
            if shown < count {
                self.rows.push(Row::More(section));
            }
        }
        self.chosen = self.chosen && self.selected.is_some_and(|row| self.is_listed_stop(row));
        if !self.chosen {
            self.selected = self.best();
        }
    }

    /// What ⏎ opens unless the user moves: the first commit, or the first
    /// file once it is known that no commit matches. Nothing until then: ⏎
    /// typed right after a message must not open a file that came up first.
    fn best(&self) -> Option<Row> {
        if self.commits.phase == Phase::Pending {
            return None;
        }
        [Row::Commit(0), Row::File(0)]
            .into_iter()
            .find(|&row| self.is_listed_stop(row))
    }

    /// A row the highlight can be on.
    fn is_stop(&self, row: Row) -> bool {
        let phase = self.group(row.section()).phase;
        match row {
            Row::Commit(_) | Row::File(_) | Row::More(_) => phase == Phase::Ready,
            Row::Notice(_) => phase == Phase::Failed,
            Row::Header(_) | Row::Excerpt(_) => false,
        }
    }

    fn is_listed_stop(&self, row: Row) -> bool {
        self.is_stop(row) && self.rows.contains(&row)
    }

    fn position(&self) -> Option<usize> {
        let selected = self.selected?;
        self.rows.iter().position(|&row| row == selected)
    }

    pub fn move_to(&mut self, key: Key, row_height: f32) -> bool {
        let next = nav::step_to(
            self.position(),
            self.rows.len(),
            key,
            nav::page(self.scroll, row_height),
            |i| self.is_stop(self.rows[i]),
        );
        self.choose(next.map(|i| self.rows[i]))
    }

    /// ⇥: the first result of the other section.
    pub fn next_section(&mut self) -> bool {
        let first = |section| {
            self.rows
                .iter()
                .copied()
                .find(|&row| row.section() == section && self.is_stop(row))
        };
        let next = match self.selected {
            Some(row) => first(row.section().other()),
            None => first(Section::Commits).or_else(|| first(Section::Files)),
        };
        self.choose(next)
    }

    fn choose(&mut self, row: Option<Row>) -> bool {
        let Some(row) = row.filter(|&row| self.is_stop(row)) else {
            return false;
        };
        self.selected = Some(row);
        self.chosen = true;
        true
    }

    /// Picks `row`, if it still can be. `… more` lists the rest and
    /// highlights the first of it.
    pub fn activate(&mut self, row: Row) -> Option<Row> {
        if !self.is_listed_stop(row) {
            return None;
        }
        self.choose(Some(row));
        if let Row::More(section) = row {
            self.group_mut(section).expanded = true;
            self.selected = Some(section.item(section.cap()));
            self.rebuild();
        }
        Some(row)
    }

    pub fn selected(&self) -> Option<Row> {
        self.selected
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// After results arrived: the first ones for a query start at the top;
    /// later ones only keep a highlight the user moved in view.
    pub fn scroll_to_results<M: Send + 'static>(&mut self, row_height: f32) -> Task<M> {
        if std::mem::take(&mut self.unanswered) {
            // A list too short to scroll does not report that it moved.
            self.scroll.offset = 0.0;
            nav::scroll_y(LIST_ID, 0.0)
        } else if self.chosen {
            self.scroll_to_selected(row_height)
        } else {
            Task::none()
        }
    }

    /// The list drawn anew starts at the top: back to where it was.
    pub fn restore_scroll<M: Send + 'static>(&self) -> Task<M> {
        nav::scroll_y(LIST_ID, self.scroll.offset)
    }

    /// The position the list is drawn at: rows that went away while it was
    /// scrolled past them pull it back up, which it does not report either.
    fn drawn_scroll(&self, row_height: f32) -> ScrollPos {
        #[allow(clippy::cast_precision_loss)]
        let content = self.rows.len() as f32 * row_height;
        ScrollPos {
            offset: self
                .scroll
                .offset
                .min((content - self.scroll.height).max(0.0)),
            ..self.scroll
        }
    }

    pub fn scroll_to_selected<M: Send + 'static>(&self, row_height: f32) -> Task<M> {
        self.reveal_offset(row_height)
            .map_or_else(Task::none, |y| nav::scroll_y(LIST_ID, y))
    }

    /// Where to scroll to see the highlighted row with what belongs to it:
    /// the heading over a section's first one, the body line under a commit.
    /// One offset: of two scrolls worked out from the same position, the
    /// second would undo the first.
    fn reveal_offset(&self, row_height: f32) -> Option<f32> {
        let at = self.position()?;
        let above = at.saturating_sub(1);
        let top = if matches!(self.rows[above], Row::Header(_)) {
            above
        } else {
            at
        };
        let bottom = match self.rows.get(at + 1) {
            Some(Row::Excerpt(_)) => at + 1,
            _ => at,
        };
        let scroll = self.drawn_scroll(row_height);
        nav::reveal_offset(scroll, top, row_height)
            .filter(|&y| y < scroll.offset)
            .or_else(|| nav::reveal_offset(scroll, bottom, row_height))
    }

    pub fn update(&mut self, message: Message) {
        // The app handles the rest: they start or stop lookups.
        if let Message::Scrolled(pos) = message {
            self.scroll = pos;
        }
    }

    pub fn view<'a>(
        &'a self,
        t: &'a Tokens,
        props: View<'a>,
        render: impl Fn(Row, bool) -> Element<'a, Message> + 'a,
    ) -> Element<'a, Message> {
        let footer = self.footer(&props);
        let input = row![
            widgets::glyph(t, "❯", t.accent()),
            withhold(
                text_input("commit message, hash, or file path…", &self.query)
                    .id(INPUT_ID)
                    .on_input(Message::QueryChanged)
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .padding(t.pad(4.0, 4.0))
                    .style(style::field_input(t))
            ),
            widgets::icon_button(t, "×", t.dim, "close search", Message::Dismiss),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);

        let results: Element<'a, Message> = if self.is_blank() {
            container(widgets::empty_hint(t, props.hint))
                .height(Length::Fill)
                .into()
        } else {
            virtual_list(
                LIST_ID,
                self.rows.len(),
                row_height(t),
                0.0,
                self.drawn_scroll(row_height(t)),
                move |i| self.row_view(t, &props, self.rows[i], &render),
                Message::Scrolled,
            )
        };
        column![
            input,
            results,
            dim(t, footer).wrapping(iced::widget::text::Wrapping::Word)
        ]
        .spacing(4)
        .height(Length::Fill)
        .into()
    }

    fn row_view<'a>(
        &'a self,
        t: &'a Tokens,
        props: &View<'a>,
        line: Row,
        render: &impl Fn(Row, bool) -> Element<'a, Message>,
    ) -> Element<'a, Message> {
        let section = line.section();
        let group = self.group(section);
        let about = match section {
            Section::Commits => &props.commits,
            Section::Files => &props.files,
        };
        let content: Element<'a, Message> = match line {
            Row::Header(_) => {
                let title = match section {
                    Section::Commits => "COMMITS",
                    Section::Files => "FILE HISTORIES",
                };
                let count = match group.phase {
                    Phase::Pending => "Searching…".into(),
                    Phase::Failed => String::new(),
                    Phase::Ready if about.truncated => {
                        format!("first {} · narrow your search", group.count)
                    }
                    Phase::Ready => group.count.to_string(),
                };
                return container(
                    row![
                        widgets::colored(t, t.title(title), t.accent())
                            .wrapping(iced::widget::text::Wrapping::None),
                        dim(t, about.scope.clone())
                            .width(Length::Fill)
                            .wrapping(iced::widget::text::Wrapping::None),
                        dim(t, count).wrapping(iced::widget::text::Wrapping::None),
                    ]
                    .spacing(t.gap(8.0))
                    .align_y(iced::Alignment::Center),
                )
                .padding(t.pad(2.0, 4.0))
                .into();
            }
            Row::Notice(_) => match (group.phase, about.error) {
                (Phase::Failed, error) => {
                    // One line here; git can say more than that.
                    let error = error.unwrap_or("search failed");
                    let line = error.lines().next().unwrap_or_default().to_owned();
                    let line = dim(t, line).wrapping(iced::widget::text::Wrapping::None);
                    row![
                        widgets::colored(t, "Retry", t.accent()),
                        widgets::tip(t, line, error.to_owned()),
                    ]
                    .spacing(t.gap(8.0))
                    .into()
                }
                (Phase::Pending, _) => dim(t, "Searching…").into(),
                (Phase::Ready, _) => dim(t, about.none.clone()).into(),
            },
            Row::More(_) => {
                let shown = group.shown(Some(section.cap()));
                dim(t, format!("… {} more", group.count - shown)).into()
            }
            Row::Commit(_) | Row::Excerpt(_) | Row::File(_) => {
                render(line, group.phase == Phase::Ready && !props.locating)
            }
        };
        // A body line is part of its commit: clicking it opens the commit.
        let target = match line {
            Row::Excerpt(i) => Row::Commit(i),
            other => other,
        };
        let selected = self.selected == Some(line);
        let message = match line {
            Row::Notice(section) => Message::Retry(section),
            _ => Message::Activate(target),
        };
        button(
            row![widgets::current_mark(t, selected), content]
                .spacing(4)
                .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .padding(t.pad(2.0, 4.0))
        .style(style::row_button(t, selected))
        .on_press_maybe((self.is_stop(target) && !props.locating).then_some(message))
        .into()
    }

    fn footer(&self, props: &View<'_>) -> String {
        if props.locating {
            return "Finding commit in history… · esc close".into();
        }
        let mut parts = Vec::new();
        if self.commits.phase == Phase::Ready && self.commits.count > 0 {
            let more = if props.commits.truncated { "+" } else { "" };
            let noun = if self.commits.count == 1 {
                "commit"
            } else {
                "commits"
            };
            parts.push(format!("{}{more} {noun}", self.commits.count));
        }
        if self.files.phase == Phase::Ready && self.files.count > 0 {
            parts.push(match self.files.count {
                1 => "1 file history".into(),
                n => format!("{n} file histories"),
            });
        }
        if parts.len() == 2 {
            parts.push("⇥ next section".into());
        }
        if !parts.is_empty() {
            parts.push("↑↓ move".into());
        }
        match self.selected {
            Some(Row::Commit(_)) => parts.push("⏎ show commit".into()),
            Some(Row::File(_)) => parts.push("⏎ show file history".into()),
            Some(Row::More(_)) => parts.push("⏎ show all".into()),
            Some(Row::Notice(_)) => parts.push("⏎ retry".into()),
            Some(Row::Header(_) | Row::Excerpt(_)) | None => {}
        }
        parts.push("esc close".into());
        parts.join(" · ")
    }
}

/// What the owner knows about a section.
pub struct About<'a> {
    /// Where it looks: `on main`, `at HEAD`.
    pub scope: String,
    /// Said when nothing matches.
    pub none: String,
    pub error: Option<&'a str>,
    pub truncated: bool,
}

pub struct View<'a> {
    /// Shown until something is typed.
    pub hint: &'static str,
    pub commits: About<'a>,
    pub files: About<'a>,
    pub locating: bool,
}

pub fn row_height(t: &Tokens) -> f32 {
    t.row(1.8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn searched(query: &str) -> State {
        let mut state = State::default();
        state.query_changed(query.into());
        state
    }

    #[test]
    fn commits_come_first_and_are_highlighted_once_they_arrive() {
        let mut state = searched("login");
        state.files_found(2);
        assert_eq!(state.selected(), None, "⏎ waits for the commits");
        state.commits_found(vec![false, true]);
        assert_eq!(state.selected(), Some(Row::Commit(0)));
        assert_eq!(
            state.rows(),
            [
                Row::Header(Section::Commits),
                Row::Commit(0),
                Row::Commit(1),
                Row::Excerpt(1),
                Row::Header(Section::Files),
                Row::File(0),
                Row::File(1),
            ]
        );
    }

    #[test]
    fn the_first_file_is_highlighted_only_when_no_commit_matches() {
        let mut state = searched("login");
        state.commits_found(Vec::new());
        assert_eq!(state.selected(), None);
        state.files_found(1);
        assert_eq!(state.selected(), Some(Row::File(0)));
    }

    #[test]
    fn a_file_the_user_moved_to_stays_highlighted_when_commits_arrive() {
        let mut state = searched("login");
        state.files_found(3);
        assert!(state.move_to(Key::Down, 20.0));
        assert!(state.move_to(Key::Down, 20.0));
        assert_eq!(state.selected(), Some(Row::File(1)));
        state.commits_found(vec![false; 30]);
        assert_eq!(state.selected(), Some(Row::File(1)));
        assert_eq!(state.activate(Row::File(1)), Some(Row::File(1)));
    }

    #[test]
    fn arrows_skip_headings_and_body_lines_and_tab_switches_sections() {
        let mut state = searched("login");
        state.commits_found(vec![true, false]);
        state.files_found(1);
        assert!(state.move_to(Key::Down, 20.0));
        assert_eq!(state.selected(), Some(Row::Commit(1)));
        assert!(state.move_to(Key::Down, 20.0));
        assert_eq!(state.selected(), Some(Row::File(0)));
        assert!(state.next_section());
        assert_eq!(state.selected(), Some(Row::Commit(0)));
        assert!(state.next_section());
        assert_eq!(state.selected(), Some(Row::File(0)));
    }

    #[test]
    fn a_section_is_cut_only_beside_another_and_more_lists_the_rest() {
        let mut state = searched("login");
        state.commits_found(vec![false; 30]);
        state.files_found(0);
        assert!(!state.rows().contains(&Row::More(Section::Commits)));

        state.files_found(9);
        assert!(!state.rows().contains(&Row::Commit(COMMITS_SHOWN)));
        assert!(!state.rows().contains(&Row::File(FILES_SHOWN)));
        assert_eq!(
            state.activate(Row::More(Section::Commits)),
            Some(Row::More(Section::Commits))
        );
        assert_eq!(state.selected(), Some(Row::Commit(COMMITS_SHOWN)));
        assert!(state.rows().contains(&Row::Commit(29)));
        assert!(state.rows().contains(&Row::More(Section::Files)));

        // One left over takes the line `1 more` would.
        state.files_found(FILES_SHOWN + 1);
        assert!(state.rows().contains(&Row::File(FILES_SHOWN)));
    }

    #[test]
    fn a_highlight_past_the_cut_keeps_its_section_whole() {
        let mut state = searched("login");
        state.commits_found(vec![false; 30]);
        assert!(state.move_to(Key::End, 20.0));
        state.files_found(3);
        assert_eq!(state.selected(), Some(Row::Commit(29)));
        assert!(state.rows().contains(&Row::Commit(29)));
    }

    #[test]
    fn rows_of_the_query_before_stay_but_cannot_be_picked() {
        let mut state = searched("login");
        state.commits_found(vec![false]);
        state.files_found(2);
        state.query_changed("logout".into());
        assert!(state.rows().contains(&Row::File(1)));
        assert_eq!(state.selected(), None);
        assert_eq!(state.activate(Row::File(1)), None);
        assert_eq!(state.activate(Row::Commit(0)), None);
        assert!(!state.move_to(Key::Down, 20.0));
        state.files_found(1);
        assert_eq!(state.activate(Row::File(1)), None);
        assert_eq!(state.activate(Row::File(0)), Some(Row::File(0)));
    }

    #[test]
    fn one_failed_section_leaves_the_other_usable() {
        let mut state = searched("login");
        state.files_found(1);
        state.failed(Section::Commits);
        assert_eq!(state.selected(), Some(Row::File(0)));
        assert!(state.move_to(Key::Up, 20.0));
        assert_eq!(state.selected(), Some(Row::Notice(Section::Commits)));
        state.pending(Section::Commits);
        assert_eq!(state.activate(Row::File(0)), Some(Row::File(0)));
    }

    #[test]
    fn going_up_shows_the_heading_and_going_down_the_body_line() {
        let mut state = searched("login");
        let mut excerpts = vec![false; 60];
        excerpts[0] = true;
        excerpts[50] = true;
        state.commits_found(excerpts);
        state.files_found(0);
        let at = |offset| ScrollPos {
            offset,
            height: 200.0,
            ..ScrollPos::default()
        };
        state.scroll = at(800.0);
        assert!(state.move_to(Key::Home, 20.0));
        assert_eq!(state.reveal_offset(20.0), Some(0.0), "COMMITS is in view");

        // Heading, 50 commits, one body line before it: row 52, body 53.
        assert_eq!(state.activate(Row::Commit(50)), Some(Row::Commit(50)));
        state.scroll = at(0.0);
        assert_eq!(state.reveal_offset(20.0), Some(54.0 * 20.0 - 200.0));
        state.scroll = at(900.0);
        assert_eq!(state.reveal_offset(20.0), None, "in view already");
    }

    #[test]
    fn a_shorter_list_is_drawn_from_where_it_can_be_scrolled_to() {
        let mut state = searched("login");
        state.commits_found(vec![false; 60]);
        state.scroll = ScrollPos {
            offset: 800.0,
            height: 200.0,
            ..ScrollPos::default()
        };
        assert!((state.drawn_scroll(20.0).offset - 800.0).abs() < f32::EPSILON);
        state.query_changed("log".into());
        state.commits_found(vec![false; 2]);
        assert!(state.drawn_scroll(20.0).offset.abs() < f32::EPSILON);
    }

    #[test]
    fn nothing_is_listed_until_something_is_typed() {
        let mut state = State::default();
        state.files_found(4);
        assert!(state.rows().is_empty());
        assert_eq!(state.selected(), None);
        state.query_changed("a".into());
        state.files_found(4);
        assert!(!state.rows().is_empty());
        state.query_changed("  ".into());
        assert!(state.rows().is_empty());
    }
}
