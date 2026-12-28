//! Modal dialog in TUI style: a bordered box with a title, explanation,
//! optional text fields and checkboxes, and `[ Cancel Esc ]` / `[ OK ⏎ ]`.
//!
//! [`Severity`] decides how careful the dialog is:
//!
//! | severity | look            | Enter confirms | "don't ask again" |
//! |----------|-----------------|----------------|-------------------|
//! | Normal   | accent (input)  | yes            | no                |
//! | Change   | yellow, `?`     | yes            | optional          |
//! | Delete   | red, `⚠`        | **no** — click | never             |
//! | Failure  | red, `✗`        | dismisses      | no                |
//!
//! [`Dialog::notice`] builds a dialog with a single `[ OK ⏎ ]` button (no
//! Cancel), used to report a failure and what to do about it.
//!
//! Generic over the purpose `P`, which the app uses to know what to do on
//! submit. Apps should not build confirmations by hand: use the app's
//! shared `confirm` helper so every delete/change asks the same way.

use iced::widget::{Column, column, container, row, space, text_editor, text_input};
use iced::{Color, Element, Length, Padding, Task};

use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::virtual_list::{ScrollPos, columns, virtual_list};
use crate::widgets::withhold::{withhold, withhold_click};
use crate::widgets::{self, colored, dim, mono};

/// Id of the multi-line text area.
pub const AREA_ID: &str = "gf-dialog-area";

/// Id of the first text field, focused when the dialog opens.
pub const FIRST_FIELD_ID: &str = "gf-dialog-field-0";

const REVIEW_ID: &str = "gf-dialog-review";

/// Widest the box gets, and its padding left and right.
const MAX_WIDTH: f32 = 640.0;
const PAD_X: f32 = 14.0;
const MAX_REVIEW_ROWS: usize = 10;

fn review_row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.5).round()
}

const FIELD_IDS: [&str; 4] = [
    FIRST_FIELD_ID,
    "gf-dialog-field-1",
    "gf-dialog-field-2",
    "gf-dialog-field-3",
];

/// Id of text field `i`, for focusing it.
pub fn field_id(i: usize) -> Option<&'static str> {
    FIELD_IDS.get(i).copied()
}

/// How careful a dialog is (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Input dialogs (new branch, new tag…).
    Normal,
    /// Changes the working tree, HEAD or a remote (checkout, pull, push…).
    Change,
    /// Deletes something that cannot be brought back from the UI.
    Delete,
    /// Reports something that went wrong; nothing runs on confirm.
    Failure,
}

impl Severity {
    fn accent(self, t: &Tokens) -> Color {
        match self {
            Self::Normal => t.accent(),
            Self::Change => t.warning(),
            Self::Delete | Self::Failure => t.error(),
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Normal => "",
            Self::Change => "? ",
            Self::Delete => "⚠ ",
            Self::Failure => "✗ ",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Field {
    pub label: String,
    pub value: String,
    pub placeholder: String,
    /// Values to pick from below the field (see [`Dialog::suggest`]).
    pub suggestions: Vec<Suggestion>,
    /// Shortcuts shown under an empty field before the user starts typing.
    quick_suggestions: usize,
    /// Highlighted match (↑/↓), an index into [`Field::matches`].
    highlight: Option<usize>,
    /// The suggestions are dropped down (▾, ↓ or typing opens them).
    open: bool,
    /// Said under the field when nothing matches what is typed.
    no_match: String,
    /// The suggestions are looked up as the user types; how that goes is
    /// said beside the label (empty: nothing to say).
    lookup: Option<String>,
    /// Typed text is hidden (tokens, passwords).
    secret: bool,
    /// The list shows only what the typed text matches. Off when the list
    /// was dropped down by ▾: a filled-in value must not hide the others.
    filtering: bool,
    /// A click on the field drops the whole list down, as its ▾ does (see
    /// [`Dialog::picks`]).
    picks: bool,
    /// Where the dropped-down list is scrolled to.
    scroll: ScrollPos,
    /// Why there is nothing to fill in just now, shown in place of the
    /// value, which is kept (see [`Dialog::fix`]).
    fixed: Option<String>,
}

/// Rows of suggestions a dropped-down list shows at a time; it scrolls
/// through the rest.
const SUGGEST_ROWS: usize = 8;

/// The list dropped down (one at a time).
const SUGGEST_LIST_ID: &str = "gf-dialog-suggestions";

fn suggest_row_height(t: &Tokens) -> f32 {
    (t.small() * 1.6).round()
}

/// A value a field offers, e.g. an existing branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub value: String,
    /// Shown dim beside it (`origin/x`, `checked out`).
    pub hint: String,
    /// Shown, but cannot be picked (the hint says why).
    pub disabled: bool,
}

impl Suggestion {
    pub fn new(value: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            hint: hint.into(),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Field {
    /// The suggestions the list shows: all of them until something is
    /// typed, then those that match it (see [`Self::typed_matches`]).
    pub fn matches(&self) -> Vec<&Suggestion> {
        if self.filtering {
            self.typed_matches()
        } else {
            self.suggestions.iter().collect()
        }
    }

    /// The suggestions the text matches: all of them while empty, else
    /// those containing it (any case), the ones starting with it first.
    fn typed_matches(&self) -> Vec<&Suggestion> {
        let typed = self.value.trim().to_lowercase();
        if typed.is_empty() {
            return self.suggestions.iter().collect();
        }
        let mut found: Vec<(bool, &Suggestion)> = self
            .suggestions
            .iter()
            .filter_map(|s| {
                let v = s.value.to_lowercase();
                v.contains(&typed).then(|| (!v.starts_with(&typed), s))
            })
            .collect();
        found.sort_by_key(|(later, _)| *later);
        found.into_iter().map(|(_, s)| s).collect()
    }

    /// Something is typed that no suggestion contains.
    pub fn unmatched(&self) -> bool {
        !self.suggestions.is_empty()
            && !self.no_match.is_empty()
            && !self.value.trim().is_empty()
            && self.typed_matches().is_empty()
    }

    /// Drops the whole list down, on the value the field already has.
    fn drop_down(&mut self) {
        self.filtering = false;
        self.open = !self.suggestions.is_empty();
        self.highlight = self
            .suggestions
            .iter()
            .position(|s| s.value == self.value.trim() && !s.disabled);
    }

    /// The highlighted match, when it can be picked.
    fn highlighted(&self) -> Option<&Suggestion> {
        let h = self.highlight?;
        self.matches().get(h).copied().filter(|s| !s.disabled)
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub label: String,
    pub value: bool,
}

/// A multi-line text box below the fields. Its text is handed back after
/// the fields' values (see [`Outcome::Submitted`]).
pub struct Area {
    pub label: String,
    pub placeholder: String,
    pub content: text_editor::Content,
}

impl Clone for Area {
    fn clone(&self) -> Self {
        Self {
            label: self.label.clone(),
            placeholder: self.placeholder.clone(),
            content: text_editor::Content::with_text(&self.content.text()),
        }
    }
}

impl std::fmt::Debug for Area {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Area")
            .field("label", &self.label)
            .field("text", &self.content.text())
            .finish()
    }
}

/// One of several options (radio buttons). An option marked dangerous
/// turns the dialog into a deletion while it is selected.
#[derive(Debug, Clone)]
pub struct Choice {
    pub label: String,
    pub options: Vec<Opt>,
    pub selected: usize,
    /// Drawn as a row of action buttons instead of radio buttons: one
    /// click runs an option, ⏎ runs the selected one, and only the
    /// option under the pointer (else the selected one) shows its lines.
    pub inline: bool,
    /// Option under the pointer (inline only).
    hovered: Option<usize>,
    /// Drawn on one (wrapping) line: `(•) a  ( ) b`, for short labels.
    pub in_a_row: bool,
    /// Inline row placement. By default choices follow all fields.
    row_after_field: Option<usize>,
}

/// The mark before a radio button's label.
fn radio(t: &Tokens, picked: bool) -> &'static str {
    match (picked, t.look.line_icons) {
        (true, false) => "(•)",
        (false, false) => "( )",
        (true, true) => "◉",
        (false, true) => "○",
    }
}

impl Choice {
    fn row<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let options = self.options.iter().enumerate().map(|(i, option)| {
            let text = format!("{} {}", radio(t, i == self.selected), option.label);
            widgets::named_button(t, &text, (!option.disabled).then_some(Message::Choose(i)))
        });
        column![
            dim(t, widgets::box_line(t, t.action(&self.label))),
            iced::widget::Row::with_children(options).spacing(4).wrap()
        ]
        .into()
    }
}

/// A line that says what to do outside gf, with a button that opens the
/// page for it (`[ Get token ↗ ]`). Shown after the fields and options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub text: String,
    /// The button's label and the page it opens; no button when `None`.
    pub open: Option<(String, String)>,
}

/// How a line under an option reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Hint,
    /// Why the option cannot run.
    Problem,
}

/// One option of a [`Choice`].
#[derive(Debug, Clone)]
pub struct Opt {
    pub label: String,
    pub dangerous: bool,
    /// Pressing it picks the option and runs it (a dangerous one is only
    /// picked: it still needs a click).
    pub key: Option<char>,
    /// Shown under the label: hints and problems.
    pub lines: Vec<(String, Tone)>,
    /// Cannot be picked (the lines say why).
    pub disabled: bool,
}

impl Opt {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            dangerous: false,
            key: None,
            lines: Vec::new(),
            disabled: false,
        }
    }

    pub fn key(mut self, key: char) -> Self {
        self.key = Some(key);
        self
    }

    pub fn line(mut self, text: impl Into<String>, tone: Tone) -> Self {
        self.lines.push((text.into(), tone));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[derive(Debug, Clone)]
struct Review {
    entries: Vec<String>,
    widest: usize,
    scroll: ScrollPos,
}

#[derive(Debug, Clone)]
pub struct Dialog<P> {
    pub title: String,
    pub body: Vec<String>,
    review: Option<Review>,
    pub fields: Vec<Field>,
    pub area: Option<Area>,
    pub checks: Vec<Check>,
    pub choice: Option<Choice>,
    pub link: Option<Link>,
    pub confirm_label: String,
    pub severity: Severity,
    pub purpose: P,
    /// Text field with keyboard focus at the last key: ↑/↓/⇥ go to it.
    focused: Option<usize>,
    /// Validation message shown above the buttons.
    pub error: Option<String>,
    /// Key of a skippable confirmation; shows a "don't ask again" box.
    pub remember: Option<String>,
    dont_ask: bool,
    /// Only one button (no Cancel): the dialog just informs.
    notice: bool,
    /// The action can be undone with ⌘Z (said instead of "cannot be
    /// undone" under a deletion).
    undoable: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Field(usize, String),
    /// A suggestion clicked: field, value.
    Suggest(usize, String),
    /// ↑/↓ in the suggestions of the first field that has some.
    SuggestMove(isize),
    /// ⇥: the highlighted (else the first) suggestion into the field.
    Complete,
    /// ▾ beside field `i`: drop its suggestions down or close them.
    ToggleSuggestions(usize),
    /// A click on field `i` (see [`Dialog::picks`]): the whole list.
    DropDown(usize),
    /// The dropped-down list of field `i` was scrolled.
    SuggestScrolled(usize, ScrollPos),
    /// Esc while suggestions are dropped down.
    CloseSuggestions,
    Area(text_editor::Action),
    ReviewScrolled(ScrollPos),
    Check(usize),
    Choose(usize),
    /// Inline option clicked: picks it and runs it.
    Pick(usize),
    /// Pointer over an inline option (`None`: left it).
    Hover(Option<usize>),
    /// The [`Link`]'s button: the app opens the page; the dialog stays.
    OpenLink(String),
    DontAsk,
    Submit,
    Cancel,
}

/// What the user decided.
#[derive(Debug, Clone)]
pub enum Outcome<P> {
    Submitted {
        purpose: P,
        /// The fields' values (trimmed), then the text area's text (with
        /// trailing whitespace removed) when the dialog has one.
        values: Vec<String>,
        checks: Vec<bool>,
        /// Selected option of the choice, if the dialog has one.
        choice: Option<usize>,
        /// Set when "don't ask again" was ticked: the confirmation key.
        dont_ask_again: Option<String>,
    },
    Cancelled {
        purpose: P,
    },
}

impl<P: Clone> Dialog<P> {
    pub fn confirm(
        title: impl Into<String>,
        body: Vec<String>,
        confirm_label: impl Into<String>,
        purpose: P,
    ) -> Self {
        Self {
            title: title.into(),
            body,
            review: None,
            fields: Vec::new(),
            area: None,
            checks: Vec::new(),
            choice: None,
            link: None,
            confirm_label: confirm_label.into(),
            severity: Severity::Normal,
            purpose,
            focused: None,
            error: None,
            remember: None,
            dont_ask: false,
            notice: false,
            undoable: false,
        }
    }

    /// A failure report with a single `[ OK ⏎ ]` button; Enter and Esc
    /// both dismiss it.
    pub fn notice(title: impl Into<String>, body: Vec<String>, purpose: P) -> Self {
        Self {
            notice: true,
            ..Self::confirm(title, body, "OK", purpose).severity(Severity::Failure)
        }
    }

    /// A scrollable list of the exact items affected by this confirmation.
    pub fn review(mut self, entries: Vec<String>) -> Self {
        if let Some(widest) = entries.iter().map(|line| columns(line)).max() {
            self.review = Some(Review {
                entries,
                widest,
                scroll: ScrollPos::default(),
            });
        }
        self
    }

    pub fn severity(mut self, severity: Severity) -> Self {
        self.severity = severity;
        self
    }

    /// The action can be undone (⌘Z): the footer says so.
    pub fn undoable(mut self) -> Self {
        self.undoable = true;
        self
    }

    /// Offer "don't ask again" (ignored for deletions, which always ask).
    pub fn remember_as(mut self, key: impl Into<String>) -> Self {
        if self.severity != Severity::Delete {
            self.remember = Some(key.into());
        }
        self
    }

    pub fn field(
        mut self,
        label: impl Into<String>,
        value: impl Into<String>,
        placeholder: impl Into<String>,
    ) -> Self {
        self.fields.push(Field {
            label: label.into(),
            value: value.into(),
            placeholder: placeholder.into(),
            suggestions: Vec::new(),
            quick_suggestions: 0,
            highlight: None,
            open: false,
            no_match: String::new(),
            lookup: None,
            secret: false,
            filtering: true,
            picks: false,
            scroll: ScrollPos::default(),
            fixed: None,
        });
        self
    }

    /// The last field's suggestions arrive while the user types (see
    /// [`Self::looked_up`]).
    pub fn looks_up(mut self) -> Self {
        if let Some(f) = self.fields.last_mut() {
            f.lookup = Some(String::new());
        }
        self
    }

    /// What was found for the text of field `i`, and what to say of it.
    pub fn looked_up(&mut self, i: usize, found: Vec<Suggestion>, status: impl Into<String>) {
        if let Some(f) = self.fields.get_mut(i) {
            f.highlight = None;
            f.suggestions = found;
            f.lookup = Some(status.into());
        }
    }

    /// The last field hides what is typed (tokens, passwords).
    pub fn secret(mut self) -> Self {
        if let Some(field) = self.fields.last_mut() {
            field.secret = true;
        }
        self
    }

    /// Values the last field offers below it (filtered as one types,
    /// ↑/↓ highlight, ⏎ or ⇥ picks, a click picks).
    /// `no_match` is said when none matches what is typed.
    pub fn suggest(mut self, suggestions: Vec<Suggestion>, no_match: impl Into<String>) -> Self {
        if let Some(f) = self.fields.last_mut() {
            f.suggestions = suggestions;
            f.no_match = no_match.into();
        }
        self
    }

    /// The last field is for picking one of its suggestions rather than for
    /// new text: a click on it drops the whole list down.
    pub fn picks(mut self) -> Self {
        if let Some(field) = self.fields.last_mut() {
            field.picks = true;
        }
        self
    }

    /// Field `i` cannot be filled in while something else in the dialog
    /// settles it: it says `why` instead, and keeps its value for when it
    /// can be again (`None`). It keeps its place, so nothing below moves.
    pub fn fix(&mut self, i: usize, why: Option<String>) {
        if let Some(f) = self.fields.get_mut(i) {
            if why.is_some() {
                f.open = false;
                f.highlight = None;
            }
            f.fixed = why;
        }
    }

    /// Tells which field has the keyboard, before a key is handled.
    pub fn set_focused(&mut self, field: Option<usize>) {
        self.focused = field;
    }

    /// The field whose suggestions are dropped down. (A list with no match
    /// is not shown, so it is not open either.)
    pub fn open_field(&self) -> Option<usize> {
        self.fields
            .iter()
            .position(|f| f.open && !f.matches().is_empty())
    }

    /// Where ⇥ goes from the focused field: the next one, then the
    /// text area, then the first again. `None` when there is no other.
    pub fn next_field(&self) -> Option<&'static str> {
        let focused = self.focused.and_then(field_id);
        let stops: Vec<&'static str> = (0..self.fields.len())
            .filter(|i| self.fields[*i].fixed.is_none())
            .filter_map(field_id)
            .chain(self.area.as_ref().map(|_| AREA_ID))
            .collect();
        let at = stops.iter().position(|id| Some(*id) == focused);
        let next = at.map_or(0, |i| (i + 1) % stops.len());
        stops.get(next).copied().filter(|_| at != Some(next))
    }

    /// Shows the first few suggestions as buttons while the last field is empty.
    pub fn quick_suggestions(mut self, count: usize) -> Self {
        if let Some(field) = self.fields.last_mut() {
            field.quick_suggestions = count;
        }
        self
    }

    /// The field ↑/↓/⇥ drive: the one dropped down, else the focused one;
    /// with none focused the first with suggestions.
    fn suggesting(&mut self) -> Option<(usize, &mut Field)> {
        let offers = |i: &usize| {
            self.fields
                .get(*i)
                .is_some_and(|f| f.fixed.is_none() && !f.suggestions.is_empty())
        };
        let i = self
            .open_field()
            .filter(offers)
            .or_else(|| match self.focused {
                Some(i) => Some(i).filter(offers),
                None => (0..self.fields.len()).find(offers),
            })?;
        self.fields.get_mut(i).map(|f| (i, f))
    }

    /// Scrolls the dropped-down list to the highlighted suggestion, or to
    /// its start with none: after it opens, a key moves the highlight, or
    /// typing changes what is listed.
    pub fn reveal_suggestion(&self, t: &Tokens) -> Task<Message> {
        let Some(f) = self.open_field().and_then(|i| self.fields.get(i)) else {
            return Task::none();
        };
        f.highlight.map_or_else(
            || nav::scroll_y(SUGGEST_LIST_ID, 0.0),
            |h| nav::reveal_row(SUGGEST_LIST_ID, h, suggest_row_height(t)),
        )
    }

    /// Whether ↑/↓/⇥ go to a field's suggestions.
    pub fn has_suggestions(&self) -> bool {
        let offers = |f: &Field| f.lookup.is_some() || !f.suggestions.is_empty();
        self.fields.iter().any(offers)
    }

    /// A field's suggestions are dropped down (Esc closes them first).
    pub fn suggestions_open(&self) -> bool {
        self.open_field().is_some()
    }

    fn close_suggestions(&mut self) {
        for f in &mut self.fields {
            f.open = false;
            f.highlight = None;
            f.scroll = ScrollPos::default();
        }
    }

    fn pick(&mut self, i: usize, value: String) {
        if let Some(f) = self.fields.get_mut(i) {
            f.value = value;
            self.error = None;
        }
        self.close_suggestions();
    }

    /// A multi-line text box (one per dialog), shown after the fields.
    pub fn area(
        mut self,
        label: impl Into<String>,
        text: &str,
        placeholder: impl Into<String>,
    ) -> Self {
        self.area = Some(Area {
            label: label.into(),
            placeholder: placeholder.into(),
            content: text_editor::Content::with_text(text),
        });
        self
    }

    pub fn check(mut self, label: impl Into<String>, value: bool) -> Self {
        self.checks.push(Check {
            label: label.into(),
            value,
        });
        self
    }

    /// Radio options; `(label, dangerous)` each, `selected` first.
    pub fn choice(
        self,
        label: impl Into<String>,
        options: Vec<(String, bool)>,
        selected: usize,
    ) -> Self {
        let options = options
            .into_iter()
            .map(|(label, dangerous)| Opt {
                dangerous,
                ..Opt::new(label)
            })
            .collect();
        self.options(label, options, selected)
    }

    /// Options with keys and lines (see [`Opt`]); `selected` first.
    pub fn options(mut self, label: impl Into<String>, options: Vec<Opt>, selected: usize) -> Self {
        self.choice = Some(Choice {
            label: label.into(),
            options,
            selected,
            inline: false,
            hovered: None,
            in_a_row: false,
            row_after_field: None,
        });
        self
    }

    /// Options with short labels on one line (see [`Choice::in_a_row`]).
    pub fn options_in_a_row(
        mut self,
        label: impl Into<String>,
        options: Vec<Opt>,
        selected: usize,
    ) -> Self {
        self = self.options(label, options, selected);
        if let Some(c) = self.choice.as_mut() {
            c.in_a_row = true;
        }
        self
    }

    /// Inserts a row of options after a field, or takes it out with `None`.
    pub fn set_options_after_field(
        &mut self,
        field: usize,
        row: Option<(String, Vec<Opt>, usize)>,
    ) {
        self.choice = row.map(|(label, options, selected)| Choice {
            label,
            options,
            selected,
            inline: false,
            hovered: None,
            in_a_row: true,
            row_after_field: Some(field),
        });
    }

    /// A line with a button that opens a page (see [`Link`]).
    pub fn link(mut self, link: Link) -> Self {
        self.link = Some(link);
        self
    }

    /// Options as action buttons in place of the confirm button (see
    /// [`Choice::inline`]); `selected` runs on ⏎.
    pub fn actions(mut self, options: Vec<Opt>, selected: usize) -> Self {
        self = self.options("", options, selected);
        if let Some(c) = self.choice.as_mut() {
            c.inline = true;
        }
        self
    }

    /// A letter key: picks the option it belongs to and runs it (only
    /// picks a dangerous one). `None` when no enabled option has the key.
    pub fn key(&mut self, key: char) -> Option<Outcome<P>> {
        let i = self.choice.as_ref().and_then(|c| {
            c.options
                .iter()
                .position(|o| o.key == Some(key) && !o.disabled)
        })?;
        let _ = self.update(Message::Choose(i));
        self.enter()
    }

    /// Whether `key` belongs to an option.
    pub fn has_key(&self, key: char) -> bool {
        self.choice
            .as_ref()
            .is_some_and(|c| c.options.iter().any(|o| o.key == Some(key)))
    }

    /// The severity in effect: a dangerous option makes it a deletion.
    fn effective_severity(&self) -> Severity {
        let dangerous = self
            .choice
            .as_ref()
            .and_then(|c| c.options.get(c.selected))
            .is_some_and(|o| o.dangerous);
        if dangerous {
            Severity::Delete
        } else {
            self.severity
        }
    }

    pub fn has_fields(&self) -> bool {
        !self.fields.is_empty()
    }

    /// Handles a message. `Some(outcome)` closes the dialog.
    pub fn update(&mut self, message: Message) -> Option<Outcome<P>> {
        match message {
            Message::Field(i, v) => {
                self.close_suggestions();
                if let Some(f) = self.fields.get_mut(i) {
                    f.value = v;
                    // Typing shows what matches.
                    f.open = f.lookup.is_some() || !f.suggestions.is_empty();
                    f.filtering = true;
                    self.error = None;
                }
                None
            }
            Message::ToggleSuggestions(i) => {
                let open = self.fields.get(i).is_some_and(|f| f.open);
                self.close_suggestions();
                if let Some(f) = self.fields.get_mut(i).filter(|_| !open) {
                    f.drop_down();
                }
                None
            }
            Message::DropDown(i) => {
                self.close_suggestions();
                if let Some(f) = self.fields.get_mut(i) {
                    f.drop_down();
                }
                None
            }
            Message::SuggestScrolled(i, scroll) => {
                if let Some(f) = self.fields.get_mut(i) {
                    f.scroll = scroll;
                }
                None
            }
            Message::CloseSuggestions => {
                self.close_suggestions();
                None
            }
            Message::Suggest(i, value) => {
                let allowed = self.fields.get(i).is_some_and(|f| {
                    f.suggestions
                        .iter()
                        .any(|s| s.value == value && !s.disabled)
                });
                if allowed {
                    self.pick(i, value);
                }
                None
            }
            Message::SuggestMove(by) => {
                if let Some((_, f)) = self.suggesting() {
                    // A value that is one of them is where the keys start.
                    if !f.open && f.suggestions.iter().any(|s| s.value == f.value.trim()) {
                        f.drop_down();
                        if f.highlight.is_some() {
                            return None;
                        }
                    }
                    f.open = true;
                    let matches = f.matches();
                    let enabled: Vec<usize> = (0..matches.len())
                        .filter(|j| !matches[*j].disabled)
                        .collect();
                    let at = f
                        .highlight
                        .and_then(|h| enabled.iter().position(|j| *j == h));
                    f.highlight = match (at, by.is_negative()) {
                        _ if enabled.is_empty() => None,
                        (None, false) => enabled.first().copied(),
                        (None, true) => enabled.last().copied(),
                        // Up from the first match leaves the list.
                        (Some(0), true) => None,
                        (Some(k), true) => Some(enabled[k - 1]),
                        (Some(k), false) => Some(enabled[(k + 1).min(enabled.len() - 1)]),
                    };
                }
                None
            }
            Message::Complete => {
                if let Some((i, f)) = self.suggesting() {
                    // A whole name stays, though a longer one is listed first.
                    let whole = |s: &&Suggestion| !s.disabled && s.value == f.value.trim();
                    let value = f
                        .highlighted()
                        .or_else(|| f.suggestions.iter().find(whole))
                        .or_else(|| f.typed_matches().into_iter().find(|s| !s.disabled))
                        .map(|s| s.value.clone());
                    if let Some(value) = value {
                        self.pick(i, value);
                    }
                }
                None
            }
            Message::ReviewScrolled(scroll) => {
                if let Some(review) = self.review.as_mut() {
                    review.scroll = scroll;
                }
                None
            }
            Message::Area(action) => {
                if let Some(a) = self.area.as_mut() {
                    a.content.perform(action);
                }
                None
            }
            Message::Check(i) => {
                self.close_suggestions();
                if let Some(c) = self.checks.get_mut(i) {
                    c.value = !c.value;
                }
                None
            }
            Message::Choose(i) => {
                self.close_suggestions();
                let enabled = |c: &&mut Choice| c.options.get(i).is_some_and(|o| !o.disabled);
                if let Some(c) = self.choice.as_mut().filter(enabled) {
                    c.selected = i;
                }
                None
            }
            Message::Pick(i) => {
                let enabled = self
                    .choice
                    .as_ref()
                    .and_then(|c| c.options.get(i))
                    .is_some_and(|o| !o.disabled);
                if !enabled {
                    return None;
                }
                let _ = self.update(Message::Choose(i));
                self.update(Message::Submit)
            }
            Message::Hover(i) => {
                if let Some(c) = self.choice.as_mut() {
                    c.hovered = i;
                }
                None
            }
            Message::DontAsk => {
                self.dont_ask = !self.dont_ask;
                None
            }
            Message::OpenLink(_) => None,
            // ⏎ on a highlighted suggestion picks it; the next ⏎ submits.
            Message::Submit
                if let Some((i, value)) = self.fields.iter().enumerate().find_map(|(i, f)| {
                    f.highlighted()
                        .filter(|s| s.value != f.value.trim())
                        .map(|s| (i, s.value.clone()))
                }) =>
            {
                self.pick(i, value);
                None
            }
            Message::Submit => Some(Outcome::Submitted {
                purpose: self.purpose.clone(),
                values: self
                    .fields
                    .iter()
                    .map(|f| f.value.trim().to_owned())
                    .chain(
                        self.area
                            .as_ref()
                            .map(|a| a.content.text().trim_end().to_owned()),
                    )
                    .collect(),
                checks: self.checks.iter().map(|c| c.value).collect(),
                choice: self.choice.as_ref().map(|c| c.selected),
                dont_ask_again: self.remember.clone().filter(|_| self.dont_ask),
            }),
            Message::Cancel => Some(Outcome::Cancelled {
                purpose: self.purpose.clone(),
            }),
        }
    }

    /// Submit triggered by Enter: ignored for deletions.
    pub fn enter(&mut self) -> Option<Outcome<P>> {
        if self.effective_severity() == Severity::Delete {
            None
        } else {
            self.update(Message::Submit)
        }
    }

    /// Lets a keyboard user inspect a long confirmation list.
    pub fn review_nav(&self, key: Key, t: &Tokens) -> Option<Task<Message>> {
        let review = self.review.as_ref()?;
        let height = review_row_height(t);
        let page = if review.scroll.height > height {
            review.scroll.height - height
        } else {
            height * 10.0
        };
        Some(match key {
            Key::Up => nav::scroll_by(REVIEW_ID, -height),
            Key::Down => nav::scroll_by(REVIEW_ID, height),
            Key::PageUp => nav::scroll_by(REVIEW_ID, -page),
            Key::PageDown => nav::scroll_by(REVIEW_ID, page),
            Key::Home => nav::scroll_y(REVIEW_ID, 0.0),
            Key::End => iced::widget::operation::snap_to_end(REVIEW_ID),
            _ => return None,
        })
    }

    pub fn view<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let severity = self.effective_severity();
        let danger = severity == Severity::Delete;
        let accent = severity.accent(t);
        let mut col = Column::new()
            .spacing(t.gap(6.0))
            .push(widgets::window_title(
                t,
                &format!("{}{}", severity.glyph(), self.title),
                accent,
            ));
        for line in &self.body {
            col = col.push(mono(t, widgets::box_line(t, line)));
        }
        if let Some(review) = &self.review {
            let row_height = review_row_height(t);
            let rows =
                u16::try_from(review.entries.len().min(MAX_REVIEW_ROWS)).expect("at most 10 rows");
            let list = virtual_list(
                REVIEW_ID,
                review.entries.len(),
                row_height,
                t.cols(review.widest + 3),
                review.scroll,
                |i| {
                    mono(t, review.entries[i].as_str())
                        .wrapping(iced::widget::text::Wrapping::None)
                        .into()
                },
                Message::ReviewScrolled,
            );
            col = col
                .push(container(list).height(Length::Fixed(row_height * (f32::from(rows) + 1.0))));
        }
        // With a ▾ beside some field, every field leaves its room, so the
        // inputs (and a list dropped over them) share one right edge.
        let toggle_width = (t.glyph_width() + 16.0).ceil();
        let any_toggle = self.has_suggestions();
        for (i, f) in self.fields.iter().enumerate() {
            // A long placeholder (a folder path) loses its start, not the
            // end that tells it apart.
            let placeholder =
                widgets::format::truncate_front(&f.placeholder, inner_cols(t).saturating_sub(4));
            let mut input = text_input(&placeholder, &f.value)
                .secure(f.secret)
                .on_input(move |v| Message::Field(i, v))
                .font(widgets::text_font(t))
                .size(t.font_size)
                .padding(t.pad(4.0, 4.0))
                .style(style::field_input(t));
            if let Some(id) = FIELD_IDS.get(i) {
                input = input.id(*id);
            }
            if !danger {
                input = input.on_submit(Message::Submit);
            }
            // Once it is down a click only moves the cursor.
            let down = f.open && !f.matches().is_empty();
            let drop = (f.picks && !down).then_some(Message::DropDown(i));
            let input = withhold_click(input, drop);
            // One layout for as long as the dialog is up: another one would
            // take the keyboard from the field.
            let offers = f.lookup.is_some() || !f.suggestions.is_empty();
            let input: Element<'a, Message> = if let Some(why) = &f.fixed {
                let why = dim(t, why.as_str())
                    .size(t.font_size)
                    .wrapping(iced::widget::text::Wrapping::None);
                let shown = container(why)
                    .width(Length::Fill)
                    .padding(t.pad(4.0, 4.0))
                    .clip(true)
                    .style(style::fixed_field(t));
                row![shown, space().width(Length::Fixed(toggle_width))]
                    .spacing(2)
                    .into()
            } else if !offers {
                if any_toggle {
                    row![input, space().width(Length::Fixed(toggle_width))]
                        .spacing(2)
                        .into()
                } else {
                    input
                }
            } else {
                let toggle = iced::widget::button(widgets::glyph(
                    t,
                    if f.open { "▴" } else { "▾" },
                    t.control(t.accent()),
                ))
                .padding(Padding::from([4, 8]))
                .width(Length::Fixed(toggle_width))
                .style(style::glyph_button(t, t.accent()))
                .on_press(Message::ToggleSuggestions(i));
                // The list drops down under the input alone (▾ stays
                // beside it), and only when there is something to pick.
                let list = (f.open && !f.matches().is_empty()).then(|| suggestion_list(t, i, f));
                // The ▾ is part of the base: pressing it toggles the list
                // rather than dismissing it first.
                let base = row![input, widgets::tip(t, toggle, "existing ones  ↓".into())]
                    .spacing(2)
                    .align_y(iced::Alignment::Center);
                widgets::dropdown::dropdown(
                    base,
                    list,
                    toggle_width + 2.0,
                    Message::CloseSuggestions,
                )
            };
            // What is typed matches nothing: said beside the label, so
            // nothing below is covered.
            let said = f.lookup.as_deref().filter(|status| !status.is_empty());
            let said = said.or((f.fixed.is_none() && f.unmatched()).then_some(f.no_match.as_str()));
            let label: Element<'a, Message> = if let Some(said) = said {
                row![
                    dim(t, widgets::box_line(t, t.action(&f.label))),
                    colored(t, format!("· {said}"), t.accent()).size(t.small())
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center)
                .into()
            } else {
                dim(t, widgets::box_line(t, t.action(&f.label))).into()
            };
            col = col.push(column![label, input].spacing(t.gap(2.0)));
            if f.quick_suggestions > 0 && f.value.is_empty() {
                let presets = f
                    .suggestions
                    .iter()
                    .take(f.quick_suggestions)
                    .map(|suggestion| {
                        let pick = (!suggestion.disabled)
                            .then(|| Message::Suggest(i, suggestion.value.clone()));
                        widgets::named_button(t, &suggestion.hint, pick)
                    });
                col = col.push(iced::widget::Row::with_children(presets).spacing(4).wrap());
            }
            if let Some(choice) = self
                .choice
                .as_ref()
                .filter(|c| c.row_after_field == Some(i))
            {
                col = col.push(choice.row(t));
            }
        }
        if let Some(area) = &self.area {
            let editor = withhold(
                text_editor(&area.content)
                    .id(AREA_ID)
                    .placeholder(area.placeholder.as_str())
                    .padding(t.pad(5.0, 4.0))
                    .on_action(Message::Area)
                    .key_binding(|key| {
                        use iced::keyboard::{Key, key::Named};
                        match key.key.as_ref() {
                            // ⌘⏎ confirms (the app reads it): no newline.
                            Key::Named(Named::Enter) if key.modifiers.command() => {
                                Some(text_editor::Binding::Sequence(Vec::new()))
                            }
                            _ => text_editor::Binding::from_key_press(key),
                        }
                    })
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .height(Length::Fixed(t.font_size * 9.0))
                    .style(style::text_area(t)),
            );
            col = col.push(
                column![dim(t, widgets::box_line(t, t.action(&area.label))), editor]
                    .spacing(t.gap(2.0)),
            );
        }
        let inline = self.choice.as_ref().filter(|c| c.inline);
        if let Some(choice) = self
            .choice
            .as_ref()
            .filter(|c| c.in_a_row && c.row_after_field.is_none())
        {
            col = col.push(choice.row(t));
        }
        if let Some(choice) = self.choice.as_ref().filter(|c| !c.inline && !c.in_a_row) {
            col = col.push(dim(t, widgets::box_line(t, t.action(&choice.label))));
            for (i, o) in choice.options.iter().enumerate() {
                let picked = i == choice.selected;
                let key = o.key.map(|k| format!("[{k}] ")).unwrap_or_default();
                let text = format!("{} {key}{}", radio(t, picked), o.label);
                let pick = (!o.disabled).then_some(Message::Choose(i));
                // An option and what it means are one group.
                let mut option = Column::new().spacing(6).push(if o.dangerous && picked {
                    widgets::danger_button(t, &text, pick)
                } else {
                    widgets::named_button(t, &text, pick)
                });
                for (line, tone) in &o.lines {
                    let color = match tone {
                        Tone::Hint => t.dim,
                        Tone::Problem => t.error(),
                    };
                    let line = colored(t, widgets::box_line(t, format!("      {line}")), color);
                    option = option.push(if t.look.neutral_controls {
                        // Under the option's words, past its radio mark.
                        container(line.size(t.small())).padding(Padding {
                            left: t.look.button_padding.left + t.icon_size() + 6.0,
                            ..Padding::ZERO
                        })
                    } else {
                        container(line)
                    });
                }
                col = col.push(option);
            }
        }
        if let Some(link) = &self.link {
            let mut line = row![mono(t, widgets::box_line(t, &link.text)).width(Length::Fill)]
                .spacing(6)
                .align_y(iced::Alignment::Center);
            if let Some((label, url)) = &link.open {
                line = line.push(widgets::tip(
                    t,
                    widgets::text_button(t, label, None, Some(Message::OpenLink(url.clone()))),
                    format!("open {url}"),
                ));
            }
            col = col.push(line);
        }
        for (i, c) in self.checks.iter().enumerate() {
            let label = format!("{} {}", if c.value { "■" } else { "□" }, c.label);
            col = col.push(widgets::text_button(
                t,
                &label,
                None,
                Some(Message::Check(i)),
            ));
        }
        if self.remember.is_some() {
            let label = format!(
                "{} don't ask again (reset with :confirm reset)",
                if self.dont_ask { "■" } else { "□" }
            );
            col = col.push(widgets::text_button(
                t,
                &label,
                None,
                Some(Message::DontAsk),
            ));
        }
        if let Some(e) = &self.error {
            col = col.push(colored(
                t,
                widgets::box_line(t, format!("⚠ {e}")),
                t.error(),
            ));
        }
        if let Some(choice) = inline {
            // Full width (up to the cap) whatever the hint says, so
            // hovering cannot resize the box.
            let content = col.push(inline_actions(t, choice)).width(Length::Fill);
            return self.frame(t, accent, content);
        }
        let confirm = if danger {
            widgets::danger_button(t, &self.confirm_label, Some(Message::Submit))
        } else {
            widgets::primary_button(t, &self.confirm_label, Some("⏎"), Some(Message::Submit))
        };
        let mut buttons = row![space().width(Length::Fill)].spacing(6);
        if !self.notice {
            buttons = buttons.push(widgets::text_button(
                t,
                "Cancel",
                Some("Esc"),
                Some(Message::Cancel),
            ));
        }
        // The actions stand apart from what they act on.
        col = col.push(container(buttons.push(confirm)).padding(Padding {
            top: t.look.extra_gap,
            ..Padding::ZERO
        }));
        if danger {
            let note = if self.undoable {
                "⌘Z undoes it afterwards — click the red button to proceed"
            } else {
                "this cannot be undone — click the red button to proceed"
            };
            col = col.push(dim(
                t,
                if t.look.neutral_controls {
                    t.action(note)
                } else {
                    format!("└ {note}")
                },
            ));
        }

        self.frame(t, accent, col)
    }

    /// The bordered box around the dialog's content.
    fn frame<'a>(
        &'a self,
        t: &'a Tokens,
        accent: Color,
        col: Column<'a, Message>,
    ) -> Element<'a, Message> {
        container(col)
            .padding(Padding::from([
                if t.look.neutral_controls { 16.0 } else { 10.0 },
                PAD_X,
            ]))
            .max_width(MAX_WIDTH)
            .style(crate::theme::style::modal(t, accent))
            .into()
    }
}

/// The dropped-down suggestions of field `i` that match what is typed:
/// [`SUGGEST_ROWS`] at a time, the rest by scrolling.
fn suggestion_list<'a>(t: &'a Tokens, i: usize, f: &'a Field) -> Element<'a, Message> {
    let matches = f.matches();
    let total = matches.len();
    let height = suggest_row_height(t);
    let row_at = move |k: usize| -> Element<'a, Message> {
        let s = matches[k];
        let lit = f.highlight == Some(k);
        let exact = s.value == f.value.trim();
        let name_color = if s.disabled {
            t.dim
        } else if exact {
            t.accent()
        } else {
            t.branch()
        };
        let mut name = row![].spacing(0);
        for (piece, lit_up) in match_pieces(&s.value, f.value.trim()) {
            let color = if lit_up && !s.disabled {
                t.fg
            } else {
                name_color
            };
            name = name.push(
                colored(t, piece, color)
                    .size(t.small())
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        }
        let line = row![
            widgets::current_mark(t, lit || exact),
            name,
            space().width(Length::Fill),
            dim(t, s.hint.as_str()).wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let pick = (!s.disabled).then(|| Message::Suggest(i, s.value.clone()));
        iced::widget::button(line)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .padding(t.pad_x(6.0))
            .style(style::row_button(t, lit))
            .on_press_maybe(pick)
            .into()
    };
    let list = virtual_list(
        SUGGEST_LIST_ID,
        total,
        height,
        0.0,
        f.scroll,
        row_at,
        move |pos| Message::SuggestScrolled(i, pos),
    );
    // A small window cuts even a short one: it scrolls too.
    #[allow(clippy::cast_precision_loss)]
    let shown = total.min(SUGGEST_ROWS) as f32 * height;
    container(container(list).height(Length::Fixed(shown)))
        .width(Length::Fill)
        .padding(t.gap(1.0))
        .style(crate::theme::style::modal(t, t.accent()))
        .into()
}

/// `value` cut around the first place `typed` is in it (any case):
/// `(piece, is the typed part)`. Whole when it is not in it.
fn match_pieces<'v>(value: &'v str, typed: &str) -> Vec<(&'v str, bool)> {
    let lower = value.to_lowercase();
    let typed = typed.to_lowercase();
    // Lowercasing kept the byte offsets (ASCII and most names), so the
    // place found in `lower` is the same place in `value`.
    let at = (!typed.is_empty() && lower.len() == value.len())
        .then(|| lower.find(&typed))
        .flatten()
        .filter(|at| value.is_char_boundary(*at) && value.is_char_boundary(at + typed.len()));
    let Some(at) = at else {
        return vec![(value, false)];
    };
    let end = at + typed.len();
    [
        (&value[..at], false),
        (&value[at..end], true),
        (&value[end..], false),
    ]
    .into_iter()
    .filter(|(p, _)| !p.is_empty())
    .collect()
}

/// Inline options: the lines of the option under the pointer (else the
/// selected one) and why any disabled option cannot run, then the last
/// row: a button per option (the selected one marked ⏎) and Cancel.
fn inline_actions<'a>(t: &'a Tokens, choice: &'a Choice) -> Element<'a, Message> {
    let mut buttons = row![].spacing(6);
    for (i, o) in choice.options.iter().enumerate() {
        let keys = match (o.key, i == choice.selected) {
            (Some(k), true) => format!("{k} ⏎"),
            (Some(k), false) => k.to_string(),
            (None, true) => "⏎".into(),
            (None, false) => String::new(),
        };
        let label = if o.disabled {
            format!("{} ✗", o.label)
        } else {
            o.label.clone()
        };
        let pick = (!o.disabled).then_some(Message::Pick(i));
        let shortcut = (!keys.is_empty()).then_some(keys.as_str());
        let button = if o.dangerous {
            widgets::danger_button(t, &label, pick)
        } else if i == choice.selected {
            widgets::primary_button(t, &label, shortcut, pick)
        } else {
            widgets::text_button(t, &label, shortcut, pick)
        };
        buttons = buttons.push(
            iced::widget::mouse_area(button)
                .on_enter(Message::Hover(Some(i)))
                .on_exit(Message::Hover(None)),
        );
    }
    buttons = buttons
        .push(space().width(Length::Fill))
        .push(widgets::text_button(
            t,
            "Cancel",
            Some("Esc"),
            Some(Message::Cancel),
        ));
    let shown = choice
        .hovered
        .filter(|i| choice.options.get(*i).is_some())
        .unwrap_or(choice.selected);
    let mut col = Column::new().spacing(6);
    for o in &choice.options {
        for (line, tone) in &o.lines {
            if *tone == Tone::Problem {
                col = col.push(one_line(t, widgets::box_line(t, line), t.error()));
            }
        }
    }
    // Hovering swaps the hints in place: as many rows as the option with
    // the most, one line each, so the buttons never move under the pointer
    // (moving would end the hover and start it again).
    let hints = |o: &'a Opt| o.lines.iter().filter(|(_, tone)| *tone == Tone::Hint);
    let rows = choice
        .options
        .iter()
        .map(|o| hints(o).count())
        .max()
        .unwrap_or(0);
    let mut shown_hints = choice.options.get(shown).map(|o| hints(o));
    for _ in 0..rows {
        let line = shown_hints.as_mut().and_then(Iterator::next).map_or_else(
            || widgets::box_line(t, ""),
            |(line, _)| widgets::box_line(t, line),
        );
        col = col.push(one_line(t, line, t.dim));
    }
    col.push(buttons).into()
}

/// Columns of text that fit inside the widest box.
fn inner_cols(t: &Tokens) -> usize {
    let cols = ((MAX_WIDTH - 2.0 * PAD_X) / t.char_width()).floor();
    // Truncation toward zero is the point; a negative width means none.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cols = cols.max(0.0) as usize;
    // One spare column: glyphs like ⌘ run a little wider than the estimate.
    cols.saturating_sub(1)
}

/// One line that never wraps: cut with `…` to the box's width, the whole
/// text shown on hover when cut.
fn one_line<'a>(t: &'a Tokens, line: String, color: Color) -> Element<'a, Message> {
    let fit = widgets::format::truncate_columns(&line, inner_cols(t));
    let cut = fit != line;
    let text = colored(t, fit, color).wrapping(iced::widget::text::Wrapping::None);
    if cut {
        let full = line.trim_start_matches(['│', ' ']).to_owned();
        widgets::tip_at_cursor(t, text, full)
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch_dialog() -> Dialog<()> {
        Dialog::confirm("New worktree", vec![], "Add", ())
            .field("branch", "", "")
            .suggest(
                vec![
                    Suggestion::new("main", "checked out").disabled(true),
                    Suggestion::new("fix/login", ""),
                    Suggestion::new("feature/login", "origin/feature/login"),
                ],
                "new",
            )
    }

    fn submitted(o: Option<Outcome<()>>) -> Vec<String> {
        match o {
            Some(Outcome::Submitted { values, .. }) => values,
            other => panic!("not submitted: {other:?}"),
        }
    }

    #[test]
    fn suggestions_drop_down_on_toggle_arrow_or_typing_and_close_on_a_pick() {
        let mut d = branch_dialog();
        assert!(!d.suggestions_open(), "closed when the dialog opens");
        let _ = d.update(Message::ToggleSuggestions(0));
        assert!(d.suggestions_open());
        let _ = d.update(Message::ToggleSuggestions(0));
        assert!(!d.suggestions_open(), "▾ again closes");
        let _ = d.update(Message::SuggestMove(1));
        assert!(d.suggestions_open(), "↓ opens");
        let _ = d.update(Message::CloseSuggestions);
        assert!(!d.suggestions_open(), "Esc closes");
        let _ = d.update(Message::Field(0, "fix".into()));
        assert!(d.suggestions_open(), "typing opens");
        let _ = d.update(Message::Suggest(0, "fix/login".into()));
        assert!(!d.suggestions_open() && d.fields[0].value == "fix/login");
    }

    #[test]
    fn suggestions_filter_as_one_types_prefix_first() {
        let mut d = branch_dialog();
        assert_eq!(d.fields[0].matches().len(), 3, "all while empty");
        let _ = d.update(Message::Field(0, "LOG".into()));
        let names: Vec<_> = d.fields[0]
            .matches()
            .iter()
            .map(|s| s.value.as_str())
            .collect();
        assert_eq!(names, ["fix/login", "feature/login"]);
        let _ = d.update(Message::Field(0, "fe".into()));
        assert_eq!(d.fields[0].matches()[0].value, "feature/login");
    }

    #[test]
    fn nothing_matching_drops_no_list_and_says_so_beside_the_label() {
        let mut d = branch_dialog();
        let _ = d.update(Message::Field(0, "zzz".into()));
        assert!(d.fields[0].unmatched());
        assert!(!d.suggestions_open(), "no empty list over the fields below");
        // Esc then cancels the dialog instead of closing an unseen list.
        let _ = d.update(Message::Field(0, "fix".into()));
        assert!(!d.fields[0].unmatched() && d.suggestions_open());
        let _ = d.update(Message::Field(0, String::new()));
        assert!(!d.fields[0].unmatched(), "nothing typed is not a miss");
    }

    #[test]
    fn the_typed_part_of_a_suggestion_is_cut_out_to_light_up() {
        assert_eq!(
            match_pieces("feat/Login", "log"),
            [("feat/", false), ("Log", true), ("in", false)]
        );
        assert_eq!(match_pieces("fix", "fix"), [("fix", true)]);
        assert_eq!(match_pieces("fix", ""), [("fix", false)]);
        assert_eq!(match_pieces("fix", "zz"), [("fix", false)]);
    }

    #[test]
    fn arrows_skip_disabled_and_enter_picks_before_submitting() {
        let mut d = branch_dialog();
        let _ = d.update(Message::SuggestMove(1));
        assert!(d.update(Message::Submit).is_none(), "⏎ picks first");
        assert_eq!(d.fields[0].value, "fix/login", "main is checked out");
        assert_eq!(submitted(d.update(Message::Submit)), ["fix/login"]);
    }

    #[test]
    fn tab_completes_and_clicks_ignore_disabled_ones() {
        let mut d = branch_dialog();
        let _ = d.update(Message::Field(0, "feat".into()));
        let _ = d.update(Message::Complete);
        assert_eq!(d.fields[0].value, "feature/login");
        let _ = d.update(Message::Suggest(0, "main".into()));
        assert_eq!(d.fields[0].value, "feature/login", "main cannot be picked");
        // Up from the first match leaves the list: ⏎ submits what is typed.
        let _ = d.update(Message::Field(0, "new-one".into()));
        let _ = d.update(Message::SuggestMove(-1));
        assert_eq!(submitted(d.update(Message::Submit)), ["new-one"]);
    }

    fn start_dialog() -> Dialog<()> {
        branch_dialog()
            .field("starts at", "develop", "")
            .suggest(
                vec![
                    Suggestion::new("develop", "base"),
                    Suggestion::new("main", "HEAD"),
                    Suggestion::new("release", ""),
                ],
                "no such branch",
            )
            .picks()
    }

    #[test]
    fn a_click_on_a_field_to_pick_in_drops_its_whole_list_down() {
        let mut d = start_dialog();
        let _ = d.update(Message::DropDown(1));
        assert_eq!(d.open_field(), Some(1));
        assert_eq!(d.fields[1].matches().len(), 3, "the value hides nothing");
        assert_eq!(d.fields[1].highlight, Some(0), "on the current value");
        let _ = d.update(Message::Field(1, "rel".into()));
        assert_eq!(d.fields[1].matches().len(), 1, "typing narrows");
        let _ = d.update(Message::Suggest(1, "release".into()));
        let _ = d.update(Message::ToggleSuggestions(1));
        assert_eq!(d.fields[1].matches().len(), 3, "▾ shows all again");
    }

    #[test]
    fn keys_drive_the_focused_fields_suggestions() {
        let mut d = start_dialog();
        d.set_focused(Some(1));
        let _ = d.update(Message::SuggestMove(1));
        assert_eq!(d.fields[1].highlight, Some(0), "opens on the value");
        let _ = d.update(Message::SuggestMove(1));
        assert!(d.update(Message::Submit).is_none(), "⏎ picks first");
        assert_eq!(d.fields[1].value, "main");
        assert_eq!(d.fields[0].value, "", "the branch field is left alone");
        // ⇥ on a whole name keeps it, though it is not the first one.
        let _ = d.update(Message::Complete);
        assert_eq!(d.fields[1].value, "main");
    }

    #[test]
    fn a_list_with_no_match_does_not_keep_the_keys_from_the_focused_field() {
        let mut d = start_dialog();
        let _ = d.update(Message::Suggest(1, "main".into()));
        let _ = d.update(Message::Field(0, "brand-new".into()));
        d.set_focused(Some(1));
        let _ = d.update(Message::SuggestMove(1));
        assert_eq!(d.open_field(), Some(1));
    }

    #[test]
    fn tab_goes_round_the_fields_of_the_dialog_only() {
        let mut d = start_dialog().field("folder", "", "");
        let mut stops = |focused| {
            d.set_focused(focused);
            d.next_field()
        };
        assert_eq!(stops(None), field_id(0));
        assert_eq!(stops(Some(0)), field_id(1));
        assert_eq!(stops(Some(1)), field_id(2));
        assert_eq!(stops(Some(2)), field_id(0));
        // In the folder ⇥ fills nothing in for another field.
        let _ = d.update(Message::Complete);
        assert_eq!(d.fields[0].value, "");

        let mut one = branch_dialog();
        one.set_focused(Some(0));
        assert_eq!(one.next_field(), None, "stays where it is");
        let mut text = branch_dialog().area("message", "", "");
        text.set_focused(Some(0));
        assert_eq!(text.next_field(), Some(AREA_ID));
    }

    #[test]
    fn completing_keeps_a_whole_name_another_one_starts_with() {
        let mut d = branch_dialog().field("start branch", "", "").suggest(
            vec![
                Suggestion::new("develop", "base"),
                Suggestion::new("dev", ""),
            ],
            "no such branch",
        );
        let _ = d.update(Message::Suggest(1, "dev".into()));
        d.set_focused(Some(1));
        let _ = d.update(Message::Complete);
        assert_eq!(d.fields[1].value, "dev");
        let _ = d.update(Message::Field(1, "de".into()));
        let _ = d.update(Message::Complete);
        assert_eq!(d.fields[1].value, "develop", "a part still completes");
    }

    #[test]
    fn submit_returns_trimmed_values_and_checks() {
        let mut d = Dialog::confirm("New branch", vec![], "Create", 7)
            .field("name", "", "feature/…")
            .check("switch to it", true);
        assert!(d.update(Message::Field(0, "  feat/x ".into())).is_none());
        let _ = d.update(Message::Check(0));
        match d.update(Message::Submit) {
            Some(Outcome::Submitted {
                purpose,
                values,
                checks,
                dont_ask_again,
                ..
            }) => {
                assert_eq!(purpose, 7);
                assert_eq!(values, ["feat/x"]);
                assert_eq!(checks, [false]);
                assert_eq!(dont_ask_again, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn enter_never_confirms_deletions() {
        let mut d = Dialog::confirm("Delete", vec![], "Delete", ()).severity(Severity::Delete);
        assert!(d.enter().is_none());
        let mut d = Dialog::confirm("Pull", vec![], "Pull", ()).severity(Severity::Change);
        assert!(d.enter().is_some());
    }

    #[test]
    fn dont_ask_again_only_for_changes() {
        let d = Dialog::confirm("x", vec![], "x", ())
            .severity(Severity::Delete)
            .remember_as("k");
        assert!(d.remember.is_none(), "deletions always ask");

        let mut d = Dialog::confirm("x", vec![], "x", ())
            .severity(Severity::Change)
            .remember_as("pull");
        let _ = d.update(Message::DontAsk);
        assert!(matches!(
            d.update(Message::Submit),
            Some(Outcome::Submitted { dont_ask_again: Some(k), .. }) if k == "pull"
        ));
    }

    #[test]
    fn dangerous_choice_turns_the_dialog_into_a_deletion() {
        let mut d = Dialog::confirm("Reset", vec![], "Reset", ())
            .severity(Severity::Change)
            .choice(
                "mode",
                vec![("soft".into(), false), ("hard".into(), true)],
                0,
            );
        assert_eq!(d.effective_severity(), Severity::Change);
        let _ = d.update(Message::Choose(1));
        assert_eq!(d.effective_severity(), Severity::Delete);
        assert!(d.enter().is_none(), "Enter never runs the dangerous option");
        assert!(matches!(
            d.update(Message::Submit),
            Some(Outcome::Submitted {
                choice: Some(1),
                ..
            })
        ));
        let _ = d.update(Message::Choose(9));
        assert_eq!(
            d.choice.as_ref().map(|c| c.selected),
            Some(1),
            "out of range ignored"
        );
    }

    #[test]
    fn option_keys_pick_and_run_but_skip_disabled_options() {
        let opts = || {
            vec![
                Opt::new("stash, then switch").key('s'),
                Opt::new("carry changes over").key('c').disabled(true),
            ]
        };
        let mut d = Dialog::confirm("Switch", vec![], "Switch", ())
            .severity(Severity::Change)
            .options("", opts(), 0);
        assert!(d.has_key('c') && !d.has_key('x'));
        assert!(d.key('c').is_none(), "disabled");
        let _ = d.update(Message::Choose(1));
        assert_eq!(
            d.choice.as_ref().map(|c| c.selected),
            Some(0),
            "not by click either"
        );
        assert!(matches!(
            d.key('s'),
            Some(Outcome::Submitted {
                choice: Some(0),
                ..
            })
        ));
    }

    #[test]
    fn inline_actions_run_on_click_but_not_when_disabled() {
        let mut d = Dialog::confirm("Switch", vec![], "Switch", ())
            .severity(Severity::Change)
            .actions(
                vec![
                    Opt::new("stash & switch").key('s'),
                    Opt::new("bring changes").key('c').disabled(true),
                ],
                0,
            );
        assert!(d.update(Message::Pick(1)).is_none(), "disabled");
        assert!(d.update(Message::Hover(Some(1))).is_none());
        assert_eq!(d.choice.as_ref().map(|c| c.selected), Some(0));
        assert!(matches!(
            d.update(Message::Pick(0)),
            Some(Outcome::Submitted {
                choice: Some(0),
                ..
            })
        ));
        assert!(matches!(
            d.enter(),
            Some(Outcome::Submitted {
                choice: Some(0),
                ..
            })
        ));
    }

    #[test]
    fn area_text_comes_after_the_fields() {
        let mut d = Dialog::confirm("Squash", vec![], "Squash", ())
            .field("summary", " feat ", "")
            .area("details", "line 1\nline 2\n\n", "");
        let _ = d.update(Message::Area(text_editor::Action::Move(
            text_editor::Motion::DocumentEnd,
        )));
        match d.update(Message::Submit) {
            Some(Outcome::Submitted { values, .. }) => {
                assert_eq!(values, ["feat", "line 1\nline 2"]);
            }
            other => panic!("unexpected {other:?}"),
        }
        let copy = d.clone();
        assert_eq!(
            copy.area.map(|a| a.content.text()),
            Some("line 1\nline 2\n\n".to_owned())
        );
    }

    #[test]
    fn notice_is_dismissed_with_enter() {
        let mut d = Dialog::notice("Push rejected", vec!["why".into()], 1);
        assert_eq!(d.effective_severity(), Severity::Failure);
        assert!(d.notice);
        assert!(matches!(
            d.enter(),
            Some(Outcome::Submitted { purpose: 1, .. })
        ));
    }

    #[test]
    fn options_in_a_row_pick_like_radio_buttons_and_links_leave_it_open() {
        let mut d = Dialog::confirm("Log in", vec![], "Log in", ())
            .field("server", "", "")
            .options_in_a_row(
                "service",
                vec![Opt::new("GitHub"), Opt::new("GitLab"), Opt::new("other")],
                0,
            )
            .link(Link {
                text: "Use a token".into(),
                open: Some(("Get token ↗".into(), "https://example.com".into())),
            });
        assert!(d.update(Message::Choose(1)).is_none());
        assert!(
            d.update(Message::OpenLink("https://example.com".into()))
                .is_none(),
            "opening the page does not close the dialog"
        );
        match d.update(Message::Submit) {
            Some(Outcome::Submitted { choice, .. }) => assert_eq!(choice, Some(1)),
            other => panic!("not submitted: {other:?}"),
        }
    }

    #[test]
    fn cancel_returns_the_purpose() {
        let mut d = Dialog::confirm("x", vec![], "x", 3);
        assert!(matches!(
            d.update(Message::Cancel),
            Some(Outcome::Cancelled { purpose: 3 })
        ));
    }
}
