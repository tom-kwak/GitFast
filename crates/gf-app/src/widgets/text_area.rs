//! The text box of several lines, one for all of gf: iced's editor with an
//! undo history and the keys a text box has. On its own, iced's editor has no
//! ⌘Z, types the letter of any ⌘ key it does not know (⌘Z puts a `z` in the
//! text) and deletes no words. [`TextLine`] is the history for a box of one
//! line.
//!
//! The file editor keeps its text in a [`TextArea`] too and has a widget of
//! its own (`features/code_view/edit_view.rs`).

use std::rc::Rc;
use std::sync::Arc;

use iced::advanced::text::highlighter::PlainText;
use iced::keyboard::{Key, key::Named};
use iced::widget::text_editor::{
    self, Binding, Content, Cursor, Edit, KeyPress, Motion, Position, Status, TextEditor,
};

use crate::theme::{Tokens, style};

const MAX_STEPS: usize = 1_000;

/// What the user does in the box.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Act(text_editor::Action),
    /// ⌘Z.
    Undo,
    /// ⌘⇧Z.
    Redo,
}

impl Action {
    /// Whether it can change the text.
    pub fn is_edit(&self) -> bool {
        match self {
            Self::Act(action) => action.is_edit(),
            Self::Undo | Self::Redo => true,
        }
    }
}

impl From<text_editor::Action> for Action {
    fn from(action: text_editor::Action) -> Self {
        Self::Act(action)
    }
}

/// One change to the text: `removed` at byte `at` became `inserted`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    before: Place,
    after: Place,
}

/// A cursor and its selection. (`Cursor` is not `Eq`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    at: (usize, usize),
    selection: Option<(usize, usize)>,
}

impl From<Cursor> for Place {
    fn from(cursor: Cursor) -> Self {
        let pair = |p: Position| (p.line, p.column);
        Self {
            at: pair(cursor.position),
            selection: cursor.selection.map(pair),
        }
    }
}

impl From<Place> for Cursor {
    fn from(place: Place) -> Self {
        let position = |(line, column)| Position { line, column };
        Self {
            position: position(place.at),
            selection: place.selection.map(position),
        }
    }
}

/// The text of a box, with its undo history.
#[derive(Default)]
pub struct TextArea {
    content: Content,
    /// `content` as text, to tell what an edit changed.
    text: String,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next letter typed joins the last step.
    joins: bool,
}

/// The text alone: a copy starts without a history.
impl Clone for TextArea {
    fn clone(&self) -> Self {
        Self::with_text(&self.text)
    }
}

impl std::fmt::Debug for TextArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextArea")
            .field("bytes", &self.text.len())
            .field("steps", &self.undo.len())
            .finish_non_exhaustive()
    }
}

impl TextArea {
    pub fn with_text(text: &str) -> Self {
        Content::with_text(text).into()
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the text changed.
    pub fn perform(&mut self, action: Action) -> bool {
        match action {
            Action::Act(action) => self.act(action),
            Action::Undo => self.step(false).is_some(),
            Action::Redo => self.step(true).is_some(),
        }
    }

    /// Runs an action of iced's editor; whether it changed the text.
    pub fn act(&mut self, action: text_editor::Action) -> bool {
        if !action.is_edit() {
            self.joins = false;
            self.content.perform(action);
            return false;
        }
        let before = self.content.cursor().into();
        self.content.perform(action);
        self.changed(before)
    }

    /// Moves the cursor, or selects.
    pub fn move_to(&mut self, cursor: Cursor) {
        self.joins = false;
        self.content.move_to(cursor);
    }

    /// What is typed next is a step of its own.
    pub fn end_step(&mut self) {
        self.joins = false;
    }

    /// Records what the content's last change did.
    fn changed(&mut self, before: Place) -> bool {
        let text = self.content.text();
        let Some((at, removed, inserted)) = difference(&self.text, &text) else {
            return false;
        };
        let step = Step {
            at,
            removed: removed.to_owned(),
            inserted: inserted.to_owned(),
            before,
            after: self.content.cursor().into(),
        };
        self.redo.clear();
        let last = self.undo.last_mut().filter(|_| self.joins);
        if !last.is_some_and(|last| join(last, &step)) {
            self.push(step);
        }
        self.joins = true;
        self.text = text;
        true
    }

    fn push(&mut self, step: Step) {
        if self.undo.len() == MAX_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(step);
    }

    pub fn can_step(&self, redo: bool) -> bool {
        !if redo { &self.redo } else { &self.undo }.is_empty()
    }

    /// The text and cursor before (`redo`: after) the last step; returns the
    /// text that this put in.
    pub fn step(&mut self, redo: bool) -> Option<&str> {
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let step = from.pop()?;
        let (old, new, place) = if redo {
            (&step.removed, &step.inserted, step.after)
        } else {
            (&step.inserted, &step.removed, step.before)
        };
        self.replace(step.at, old.len(), new);
        self.move_to(place.into());
        let to = if redo { &mut self.undo } else { &mut self.redo };
        to.push(step);
        let step = to.last()?;
        Some(if redo { &step.inserted } else { &step.removed })
    }

    /// Puts `new` in place of `len` bytes at `at`, as one step that ends
    /// with `cursor`.
    pub fn splice(&mut self, at: usize, len: usize, new: String, cursor: Cursor) {
        let before = self.content.cursor().into();
        let removed = self.text[at..at + len].to_owned();
        self.replace(at, len, &new);
        self.move_to(cursor);
        self.redo.clear();
        self.push(Step {
            at,
            removed,
            inserted: new,
            before,
            after: self.content.cursor().into(),
        });
    }

    fn replace(&mut self, at: usize, len: usize, new: &str) {
        let mut text = self.text.clone();
        text.replace_range(at..at + len, new);
        self.content.move_to(Cursor {
            position: position(&self.text, at + len),
            selection: (len > 0).then(|| position(&self.text, at)),
        });
        self.content
            .perform(text_editor::Action::Edit(if new.is_empty() {
                Edit::Delete
            } else {
                Edit::Paste(Arc::new(new.to_owned()))
            }));
        // An edit that starts inside a `\r\n` cannot be pointed at.
        if self.content.text() != text {
            self.content = Content::with_text(&text);
        }
        self.text = text;
    }
}

impl From<Content> for TextArea {
    fn from(content: Content) -> Self {
        Self {
            text: content.text(),
            content,
            ..Self::default()
        }
    }
}

/// The box. ⌘⏎ in it sends `submit`, or is left to the app; ⇥ is the app's.
pub fn text_area<'a, M: Clone + 'a>(
    t: &'a Tokens,
    area: &'a TextArea,
    on_action: impl Fn(Action) -> M + 'a,
    submit: Option<M>,
) -> TextEditor<'a, PlainText, M> {
    let on_action = Rc::new(on_action);
    let on_key = on_action.clone();
    let selected = area.content.cursor().selection.is_some();
    text_editor::TextEditor::new(&area.content)
        .on_action(move |action| on_action(action.into()))
        .key_binding(move |key| {
            // iced asks every box on screen, those behind a window too.
            if !matches!(key.status, Status::Focused { .. }) {
                return None;
            }
            let m = key.modifiers;
            if m.command() && matches!(key.key.as_ref(), Key::Named(Named::Enter)) {
                return submit.clone().map(Binding::Custom);
            }
            if m.command() && !m.alt() && key.key.to_latin(key.physical_key) == Some('z') {
                let step = if m.shift() {
                    Action::Redo
                } else {
                    Action::Undo
                };
                return Some(Binding::Custom(on_key(step)));
            }
            binding(key, selected)
        })
        .font(super::text_font(t))
        .size(t.font_size)
        .padding(t.pad(5.0, 4.0))
        .style(style::text_area(t))
}

/// The keys of every box of several lines; `selected`: some text is.
pub fn binding<M>(key: KeyPress, selected: bool) -> Option<Binding<M>> {
    if !matches!(key.status, Status::Focused { .. }) {
        return None;
    }
    let m = key.modifiers;
    if crate::platform::keys::types_with_alt_gr(m, key.text.as_deref()) {
        return Binding::from_key_press(key);
    }
    // Removes what `motion` passes, or what is selected.
    let remove = |motion| {
        Some(if selected {
            Binding::Backspace
        } else {
            Binding::Sequence(vec![Binding::Select(motion), Binding::Backspace])
        })
    };
    match key.key.as_ref() {
        Key::Named(Named::Backspace) if m.macos_command() => return remove(Motion::Home),
        Key::Named(Named::Backspace) if m.jump() => return remove(Motion::WordLeft),
        Key::Named(Named::Delete) if m.jump() => return remove(Motion::WordRight),
        _ => {}
    }
    // The other ⌘ letters are the app's; they must not type their letter.
    if m.command()
        && let Some(letter) = key.key.to_latin(key.physical_key)
        && (m.alt() || !matches!(letter, 'a' | 'c' | 'v' | 'x'))
    {
        return None;
    }
    Binding::from_key_press(key)
}

/// The text of a box of one line, with its undo history: the app sends ⌘Z
/// here, as iced's box has no key bindings.
#[derive(Debug, Clone, Default)]
pub struct TextLine {
    text: String,
    undo: Vec<String>,
    redo: Vec<String>,
    /// What the last change did, for the next one to join it.
    last: Option<Run>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Typing,
    Deleting,
}

impl TextLine {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The box holds `text` now. A run of typing (up to the next word) or
    /// of ⌫ is one step.
    pub fn set(&mut self, text: String) {
        if text == self.text {
            return;
        }
        let one = text.chars().count().abs_diff(self.text.chars().count()) == 1;
        let run = if one && text.starts_with(&self.text) {
            Some(Run::Typing)
        } else if one && self.text.starts_with(&text) {
            Some(Run::Deleting)
        } else {
            None
        };
        let new_word = run == Some(Run::Typing) && self.text.ends_with(char::is_whitespace);
        let old = std::mem::replace(&mut self.text, text);
        if run.is_none() || run != self.last || new_word {
            if self.undo.len() == MAX_STEPS {
                self.undo.remove(0);
            }
            self.undo.push(old);
        }
        self.redo.clear();
        self.last = run;
    }

    /// The text before (`redo`: after) the last step.
    pub fn step(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(text) = from.pop() {
            to.push(std::mem::replace(&mut self.text, text));
        }
        self.last = None;
    }
}

/// Joins `step` to `last` when both are one run of typing (up to the next
/// word) or of ⌫, so ⌘Z takes back more than a letter.
fn join(last: &mut Step, step: &Step) -> bool {
    let one = |s: &str| s.chars().count() == 1 && !s.contains('\n');
    if step.removed.is_empty() && one(&step.inserted) {
        let new_word =
            last.inserted.ends_with(char::is_whitespace) && !step.inserted.trim().is_empty();
        if last.removed.is_empty()
            && !last.inserted.contains('\n')
            && last.at + last.inserted.len() == step.at
            && !new_word
        {
            last.inserted.push_str(&step.inserted);
            last.after = step.after;
            return true;
        }
    }
    if step.inserted.is_empty()
        && one(&step.removed)
        && last.inserted.is_empty()
        && step.at + step.removed.len() == last.at
    {
        last.at = step.at;
        last.removed.insert_str(0, &step.removed);
        last.after = step.after;
        return true;
    }
    false
}

/// Where `old` and `new` differ, and what each has there.
fn difference<'a>(old: &'a str, new: &'a str) -> Option<(usize, &'a str, &'a str)> {
    if old == new {
        return None;
    }
    let same = |a: &mut dyn Iterator<Item = (u8, u8)>| a.take_while(|(a, b)| a == b).count();
    let mut start = same(&mut old.bytes().zip(new.bytes()));
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    // Never between `\r` and `\n`: the editor has no such place.
    if old[..start].ends_with('\r') {
        start -= 1;
    }
    let mut tail = same(&mut old[start..].bytes().rev().zip(new[start..].bytes().rev()));
    while !old.is_char_boundary(old.len() - tail)
        || !new.is_char_boundary(new.len() - tail)
        || (old[old.len() - tail..].starts_with('\n')
            && (old[..old.len() - tail].ends_with('\r') || new[..new.len() - tail].ends_with('\r')))
    {
        tail -= 1;
    }
    Some((
        start,
        &old[start..old.len() - tail],
        &new[start..new.len() - tail],
    ))
}

/// Byte where line `index` starts.
pub(crate) fn offset(text: &str, index: usize) -> usize {
    if index == 0 {
        return 0;
    }
    text.match_indices('\n')
        .nth(index - 1)
        .map_or(text.len(), |(at, _)| at + 1)
}

pub(crate) fn line(text: &str, index: usize) -> &str {
    let rest = &text[offset(text, index)..];
    let line = rest.split('\n').next().unwrap_or_default();
    line.strip_suffix('\r').unwrap_or(line)
}

fn position(text: &str, at: usize) -> Position {
    let before = &text[..at];
    Position {
        line: before.matches('\n').count(),
        column: at - before.rfind('\n').map_or(0, |n| n + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_takes_back_words_and_runs_of_deleting() {
        let mut line = TextLine::new("");
        let mut text = String::new();
        for c in "one two".chars() {
            text.push(c);
            line.set(text.clone());
        }
        line.set("one tw".into());
        line.set("one t".into());
        line.step(false);
        assert_eq!(line.text(), "one two");
        line.step(false);
        assert_eq!(line.text(), "one ");
        line.step(true);
        assert_eq!(line.text(), "one two");
        line.set("new".into());
        line.step(true);
        assert_eq!(line.text(), "new", "a new edit drops what could be redone");
        for _ in 0..5 {
            line.step(false);
        }
        assert_eq!(line.text(), "");
    }

    #[test]
    fn a_copy_has_the_text_and_not_the_history() {
        let mut area = TextArea::with_text("one");
        let paste = Edit::Paste(Arc::new("two ".into()));
        assert!(area.perform(text_editor::Action::Edit(paste).into()));
        let mut copy = area.clone();
        assert_eq!(copy.text(), "two one");
        assert!(!copy.perform(Action::Undo));
        assert!(area.perform(Action::Undo));
        assert_eq!(area.text(), "one");
        assert!(area.perform(Action::Redo) && !area.perform(Action::Redo));
        assert_eq!(area.content().text(), "two one");
    }

    #[test]
    fn differences_stay_on_letters_and_line_endings() {
        assert_eq!(difference("가", "각"), Some((0, "가", "각")));
        assert_eq!(difference("a\r\nb", "a\nb"), Some((1, "\r\n", "\n")));
        assert_eq!(difference("a\r\nb", "ab"), Some((1, "\r\n", "")));
        assert_eq!(difference("aa", "aaa"), Some((2, "", "a")));
        assert_eq!(difference("a", "a"), None);
    }
}
