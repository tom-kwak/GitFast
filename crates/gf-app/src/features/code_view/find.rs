//! Maps file viewer rows and comparison panes to the shared file search.

use std::sync::Arc;

use iced::Task;

use super::{Code, Document, Message, Output, Pane, Reveal, State, row_height};
use crate::app::{KeyInput, Shortcut};
use crate::feature::Update;
use crate::nav::Key;
use crate::theme::Tokens;
use crate::widgets::file_search::{self, Hit, Options, Toggle};

impl State {
    /// Whether Escape belongs to the search bar.
    pub(crate) fn find_is_open(&self) -> bool {
        self.find.is_open()
    }

    pub(super) fn open_find(&mut self) -> Update<Message, Output> {
        if !self.has_text() {
            return Update::none();
        }
        let task = if self.find.open() {
            self.search()
        } else {
            Task::none()
        };
        Update::task(Task::batch([
            task,
            file_search::focus(self.place.find_field()),
        ]))
    }

    /// The editor that ⌥⌘F asked for did not open: the bar finds, and has
    /// the keys.
    pub(crate) fn replace_unavailable(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.replace_next) {
            return Task::none();
        }
        self.find.set_replacing(false);
        let search = self.search();
        Task::batch([search, file_search::focus(self.place.find_field())])
    }

    /// Searches because the text changed, not the query: the result leaves
    /// the cursor and the view where they are.
    pub(super) fn search_again(&mut self) -> Task<Message> {
        let search = self.search();
        self.searching_again = true;
        search
    }

    pub(super) fn search(&mut self) -> Task<Message> {
        self.searching_again = false;
        let Some(Ok(document)) = self.loaded.as_ref() else {
            return Task::none();
        };
        let Some((generation, query)) = self.find.restart() else {
            return Task::none();
        };
        let options = self.find.options();
        if let Some(draft) = &self.edit {
            let text = draft.text();
            let request = self.request;
            return Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        let rows = text
                            .split('\n')
                            .map(|line| line.strip_suffix('\r').unwrap_or(line))
                            .enumerate();
                        file_search::matches(
                            &query,
                            options,
                            rows.map(|(row, line)| (row, Pane::After, line)),
                        )
                    })
                    .await
                    .unwrap_or_default()
                },
                move |hits| Message::FindResults(request, generation, hits),
            );
        }
        let document = document.clone();
        let split = self.split;
        let request = self.request;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || match document.as_ref() {
                    Document::Text(code) => matches(code, split, &query, options),
                    _ => Arc::default(),
                })
                .await
                .unwrap_or_default()
            },
            move |hits| Message::FindResults(request, generation, hits),
        )
    }

    /// Whether the text can be replaced: it is being edited, or can be.
    pub(super) fn can_replace(&self) -> bool {
        self.editing() || self.can_edit()
    }

    /// What the key does in or for the search bar, whichever of the viewer's
    /// fields has the keys (`searching`, `replacing`).
    pub(crate) fn find_bar_key(
        &self,
        k: &KeyInput,
        searching: bool,
        replacing: bool,
    ) -> Option<Message> {
        if k.shortcut == Some(Shortcut::ReplaceInFile) && self.has_text() {
            return Some(Message::ReplaceOpen);
        }
        let open = self.find_is_open() && (searching || replacing);
        if !open {
            return None;
        }
        if let Some(chord) = k.chord
            && chord.alt
            && !chord.shift
            && let Some(toggle) = Toggle::of_key(chord.key)
        {
            return Some(Message::FindToggle(toggle));
        }
        let shown = self.find.replacing() && self.editing();
        if shown && replacing && k.shortcut == Some(Shortcut::Commit) {
            return Some(Message::ReplaceAll);
        }
        let nav = k.nav?;
        match nav.key {
            Key::Enter if replacing && !nav.shift => Some(Message::Replace),
            Key::Tab if shown => Some(Message::FocusField { replace: searching }),
            _ => None,
        }
    }

    /// Shows the replace row (⌥⌘F), opening the editor for it if needed.
    pub(super) fn open_replace(&mut self) -> Update<Message, Output> {
        if !self.has_text() || !self.can_replace() {
            return self.open_find();
        }
        self.find.set_replacing(true);
        if !self.editing() {
            self.find.open();
            self.replace_next = true;
            return Update::output(Output::StartEdit { asked: true });
        }
        // To what is still to be typed.
        let field = if self.find.open() || self.find.query().is_empty() {
            self.place.find_field()
        } else {
            self.place.replace_field()
        };
        let search = if self.find.has_matches() {
            Task::none()
        } else {
            self.search()
        };
        Update::task(Task::batch([search, file_search::focus(field)]))
    }

    /// Replaces the active match and goes on to the next.
    pub(super) fn replace_one(&mut self) -> Update<Message, Output> {
        let (Some(hit), Some(pattern)) = (
            self.find.active_match().copied(),
            file_search::pattern(self.find.query(), self.find.options()),
        ) else {
            return Update::none();
        };
        let Some(draft) = &mut self.edit else {
            return Update::none();
        };
        draft.marked = None;
        draft.wanted = true;
        let (row, column) = (hit.row as usize, hit.range().start);
        let options = self.find.options();
        if !draft.replace_match(&pattern, options, self.find.replacement(), row, column) {
            return Update::none();
        }
        self.replaced = true;
        Update {
            task: self.search(),
            output: Some(Output::RevealCursor),
        }
    }

    pub(super) fn replace_all(&mut self) -> Update<Message, Output> {
        if !self.find.has_matches() {
            return Update::none();
        }
        let options = self.find.options();
        let Some(pattern) = file_search::pattern(self.find.query(), options) else {
            return Update::none();
        };
        let Some(draft) = &mut self.edit else {
            return Update::none();
        };
        draft.marked = None;
        draft.wanted = true;
        if !draft.replace_all(&pattern, options, self.find.replacement()) {
            return Update::none();
        }
        Update {
            task: self.search_again(),
            output: Some(Output::RevealCursor),
        }
    }

    pub(super) fn find_results(
        &mut self,
        request: u64,
        generation: u64,
        hits: Arc<[Hit<Pane>]>,
    ) -> Update<Message, Output> {
        if self.request == request && self.find.accept(generation, hits) {
            // While editing: the match at the cursor, not the file's first.
            let replaced = std::mem::take(&mut self.replaced);
            if let Some(draft) = &self.edit {
                let at = draft.content().cursor();
                let from = at.selection.unwrap_or(at.position);
                let row = u32::try_from(from.line).unwrap_or(u32::MAX);
                if replaced {
                    self.find.select_after(row, from.column);
                } else {
                    self.find.select_near(row, from.column);
                }
            }
            if self.searching_again {
                return Update::none();
            }
            // Opened at a line: its match, not the file's first one.
            if let Some(reveal) = self.reveal.take() {
                self.find.select_near(
                    reveal.line.saturating_sub(1),
                    reveal.column.saturating_sub(1) as usize,
                );
            }
            Update::output(Output::RevealMatch)
        } else {
            Update::none()
        }
    }

    /// Opens the editor once the text is read, with the keys in it.
    pub fn edit_on_load(&mut self) {
        self.edit_next = true;
    }

    /// Show this line once the file is loaded ([`Reveal`]).
    pub fn reveal_on_load(&mut self, reveal: Reveal) {
        self.reveal = Some(reveal);
    }

    /// The file being edited is shown for a line found in it: the cursor
    /// goes there, and to the match once the search is done.
    pub fn reveal_in_edit(&mut self, reveal: Reveal, t: &Tokens) -> Task<Message> {
        let Some(draft) = &mut self.edit else {
            return Task::none();
        };
        let column = reveal.column.saturating_sub(1) as usize;
        draft.select(reveal.line.saturating_sub(1) as usize, column..column);
        let shown = self.reveal_cursor(t);
        let Some(query) = reveal.find.filter(|query| !query.is_empty()) else {
            return shown;
        };
        self.find.open();
        self.find.set_query(query);
        shown.chain(self.search())
    }

    /// The file just loaded: to the line asked for, if any. With text to
    /// find, its search starts and its match on the line is picked when
    /// the results come ([`Self::find_results`]); without, the line is
    /// selected.
    pub(super) fn loaded_reveal(&mut self) -> Update<Message, Output> {
        let Some(reveal) = self.reveal.clone() else {
            return Update::task(self.search());
        };
        let row = reveal.line.saturating_sub(1) as usize;
        let Some(line) = self.code().and_then(|_| self.line_at(Pane::After, row)) else {
            self.reveal = None;
            return Update::task(self.search());
        };
        let (first, last) = (line.first_column(), line.last_column());
        match reveal.find {
            Some(query) if !query.is_empty() => {
                self.find.open();
                self.find.set_query(query);
            }
            _ => {
                self.anchor = (row, first);
                self.head = (row, last);
            }
        }
        // To the line now; to its match once the search is done.
        Update {
            task: self.search(),
            output: Some(Output::RevealMatch),
        }
    }

    /// What the file's search looks for and the row of its active match.
    #[cfg(test)]
    pub fn find_state(&self) -> (bool, String, Option<u32>) {
        (
            self.find.is_open(),
            self.find.query().to_owned(),
            self.find.active_match().map(|hit| hit.row),
        )
    }

    /// Whether the find bar has its replace row.
    #[cfg(test)]
    pub fn replacing(&self) -> bool {
        self.find.replacing()
    }

    /// The line marked in the editor.
    #[cfg(test)]
    pub fn marked_line(&self) -> Option<usize> {
        self.edit.as_ref()?.marked
    }

    #[cfg(test)]
    pub fn shown(&self) -> (&std::path::Path, &gf_git::FileVersion) {
        (&self.path, &self.version)
    }

    /// The selected text when it is on one line (⌘⇧F searches for it).
    pub fn selected_line(&self) -> Option<String> {
        let text = match &self.edit {
            Some(draft) => draft.content().selection()?,
            None => self.copy_selection()?,
        };
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        (!text.is_empty() && !text.contains('\n')).then(|| text.to_owned())
    }

    /// Reveal the active match using the target pane's actual viewport dimensions.
    pub(crate) fn reveal_match(&self, t: &Tokens) -> Task<Message> {
        let line_hit;
        let active = match (self.find.active_match(), &self.reveal) {
            (Some(hit), _) => Some(hit),
            // Still waiting for the search: the line asked for.
            // (Its start: the file may have changed since it was searched.)
            (None, Some(reveal)) => {
                line_hit = Hit::at(reveal.line.saturating_sub(1), Pane::After, 0..0);
                Some(&line_hit)
            }
            (None, None) => None,
        };
        let Some((hit, code)) = active.zip(self.code()) else {
            return Task::none();
        };
        let row = hit.row as usize;
        let Some(line) = self.line_at(hit.pane, row) else {
            return Task::none();
        };
        let (gutter, list) = if self.split {
            (3, hit.pane.list_id())
        } else {
            let blame = self.shown_blame().map_or(0, |_| super::blame::BLAME_COLS);
            (
                blame + code.max_line_number.to_string().len().max(3) + 3,
                self.place.list(),
            )
        };
        file_search::reveal_match(hit, line.text, t, list, t.cols(gutter), row_height(t))
    }
}

fn matches(code: &Code, split: bool, query: &str, options: Options) -> Arc<[Hit<Pane>]> {
    if split && let Some(comparison) = &code.comparison {
        let before = if comparison.deleted {
            Some(code)
        } else {
            comparison.before.as_deref()
        };
        file_search::matches(
            query,
            options,
            comparison
                .rows
                .iter()
                .enumerate()
                .flat_map(|(row, aligned)| {
                    [
                        before
                            .zip(aligned.before)
                            .map(|(source, i)| (row, Pane::Before, source.line(i))),
                        aligned.after.map(|i| (row, Pane::After, code.line(i))),
                    ]
                    .into_iter()
                    .flatten()
                }),
        )
    } else {
        file_search::matches(
            query,
            options,
            (0..code.inline_len()).filter_map(|row| {
                code.inline_line(row)
                    .map(|line| (row, Pane::After, line.text))
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::feature::Feature;

    #[test]
    fn matches_literal_text_case_insensitively_with_original_byte_ranges() {
        let text = "한글 Ä. ä. äX\r\nä.";
        let Document::Text(code) =
            Document::from_bytes(Path::new("notes.txt"), text.as_bytes().to_vec())
        else {
            panic!("expected text");
        };
        let hits = matches(&code, false, "ä.", Options::default());
        let locations: Vec<_> = hits
            .iter()
            .map(|hit| (hit.row, &code.line(hit.row as usize)[hit.range()]))
            .collect();
        assert_eq!(locations, [(0, "Ä."), (0, "ä."), (1, "ä.")]);
    }

    #[test]
    fn ignores_results_from_other_queries_or_viewers() {
        let mut state = super::super::tests::state();
        let doc = Document::from_bytes(Path::new("notes.txt"), b"old new".to_vec());
        let _ = state.update(Message::Loaded(2, Ok(Arc::new(doc))));
        let _ = state.update(Message::FindOpen);
        state.find.set_query("old".into());
        let (old, _) = state.find.restart().expect("open query");
        state.find.set_query("new".into());
        let (current, _) = state.find.restart().expect("open query");
        let hits = matches(
            state.code().expect("loaded text"),
            false,
            "new",
            Options::default(),
        );
        for (request, generation) in [(1, current), (2, old)] {
            let result = state.update(Message::FindResults(request, generation, hits.clone()));
            assert!(result.output.is_none());
            assert!(state.find.active_match().is_none());
        }
        assert!(matches!(
            state.update(Message::FindResults(2, current, hits)).output,
            Some(Output::RevealMatch)
        ));
        assert!(state.find.active_match().is_some());
    }

    #[test]
    fn a_new_query_is_revealed_after_a_search_that_must_not_move_the_view() {
        let text = |text: &str| {
            let doc = Document::from_bytes(Path::new("notes.txt"), text.as_bytes().to_vec());
            Ok(Arc::new(doc))
        };
        for query in ["", "nowhere"] {
            let mut state = super::super::tests::state();
            let _ = state.update(Message::Loaded(2, text("old")));
            let _ = state.update(Message::FindOpen);
            let _ = state.update(Message::FindQuery(query.into()));
            let _ = state.update(Message::Reloaded(2, 0, text("old new")));
            let _ = state.update(Message::FindQuery("new".into()));
            let (generation, _) = state.find.restart().expect("open query");
            let hits = matches(
                state.code().expect("loaded text"),
                false,
                "new",
                Options::default(),
            );
            assert!(matches!(
                state
                    .update(Message::FindResults(2, generation, hits))
                    .output,
                Some(Output::RevealMatch)
            ));
        }
    }
}
