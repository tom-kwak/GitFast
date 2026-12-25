//! Find in Files (⌘⇧F): a window that searches the text of every file in
//! the working tree, like the editors' Find in Files.
//!
//! ```text
//! ┌─ FIND IN FILES  working tree ────────────────────────────── × ┐
//! │ ❯ open_code_view                        [ Aa ] [ ab ] [ .* ]  │
//! │ in  *.rs, !tests/                                              │
//! │ FILES                                                       1  │
//! │ › open_code_view.rs  docs/                                     │
//! │ crates/gf-app/src/app/outputs.rs                            2  │
//! │ ›    82  pub(super) fn open_code_view(                         │
//! │     130  self.open_code_view(path, version, None)              │
//! │ 3 matches in 2 files · ↑↓ move · ⏎ open · ⌘⏎ editor · esc     │
//! └────────────────────────────────────────────────────────────────┘
//! ```
//!
//! - Typing searches after a short pause; a newer query cancels the
//!   running one. Older results stay on screen, dimmed and not pickable,
//!   until the first new ones arrive, so typing does not flash. The rest
//!   is added below while git searches on.
//! - FILES on top: the files whose path matches, whatever their content
//!   (those matching in the file name first). ⏎ opens one at its top.
//! - Below, matching lines grouped by file. ↑/↓ move between files of
//!   FILES and matching lines (the group rows are skipped); ⏎ opens the
//!   file in the Files tab at that line, with the same text searched in it; ⌘⏎ opens it in
//!   the external editor.
//! - Aa (⌥⌘C) matches case, ab (⌥⌘W) whole words, .* (⌥⌘R) a regular
//!   expression. The file mask takes git pathspecs separated by commas;
//!   `!` in front leaves those files out.
//!
//! The state lives per repository tab, so reopening the window shows the
//! last search. The app runs the search ([`search`]) with the tab's
//! repository and hands the result back ([`State::found`]).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gf_git::{CancellationToken, FileList, GrepMatch, GrepQuery, Repository};
use iced::futures::SinkExt;
use iced::widget::{Row, column, container, mouse_area, row, space, text_input};
use iced::{Element, Length, Padding, Task};
use regex::{Regex, RegexBuilder};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use crate::feature::{Cx, Feature, Update};
use crate::features::context_menu::{self, Entry, Menu};
use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::virtual_list::{ScrollPos, virtual_list};
use crate::widgets::withhold::withhold;
use crate::widgets::{self, colored, dim, format};

/// The search text field (focused when the window opens).
pub const INPUT_ID: &str = "gf-find-in-files";
/// The file mask field (⇥ from the search text).
pub const MASK_ID: &str = "gf-find-in-files-mask";
const LIST_ID: &str = "gf-find-in-files-results";

/// Typing pause before a search starts.
const DELAY: Duration = Duration::from_millis(150);
/// From the first match to showing it: what comes right after it (the
/// files found by name) is shown with it, not a moment later above it.
const FIRST_PAUSE: Duration = Duration::from_millis(20);
/// Between showing more and more of a running search.
const NEXT_PAUSE: Duration = Duration::from_millis(100);
/// Rows below the row to come back to that must be there before a running
/// search is shown: about a screen, so the list can scroll there.
const KEEP_ROWS: usize = 100;
/// Characters of a matching line shown before its first match.
const LEAD_CHARS: usize = 32;
/// Characters of a matching line shown at most.
const PREVIEW_CHARS: usize = 220;
/// Columns of the line number.
const NUMBER_COLS: usize = 6;
/// Files listed by name at most.
const NAME_LIMIT: usize = 50;

/// How the text is matched.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

impl Options {
    pub fn flip(&mut self, toggle: Toggle) {
        let option = match toggle {
            Toggle::Case => &mut self.case_sensitive,
            Toggle::Word => &mut self.whole_word,
            Toggle::Regex => &mut self.regex,
        };
        *option = !*option;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Case,
    Word,
    Regex,
}

impl Toggle {
    /// The key that flips it (⌥⌘ and this letter).
    pub fn of_key(key: char) -> Option<Self> {
        match key {
            'c' => Some(Self::Case),
            'w' => Some(Self::Word),
            'r' => Some(Self::Regex),
            _ => None,
        }
    }
}

/// What the search found, ready to draw: the files whose path matches,
/// then one row per file and per matching line, in git's (path) order.
#[derive(Debug, Default, Clone)]
pub struct Results {
    names: Vec<Named>,
    /// More files matched by path than are listed.
    names_truncated: bool,
    /// The repository has more files than were looked at by path.
    names_partial: bool,
    /// The files were looked at by path (none may have matched).
    names_known: bool,
    files: Vec<FileGroup>,
    matches: Vec<FoundLine>,
    rows: Vec<Line>,
    truncated: bool,
}

/// The files whose path matches.
#[derive(Debug, Default)]
struct Names {
    files: Vec<Named>,
    /// More matched.
    truncated: bool,
    /// The repository has more files than were looked at.
    partial: bool,
}

/// A file whose path matches.
#[derive(Debug, Clone)]
struct Named {
    path: PathBuf,
    /// The path as shown (`/` between folders).
    label: String,
    /// Byte ranges of the matches in `label`.
    marks: Vec<Range<usize>>,
}

#[derive(Debug, Clone)]
struct FileGroup {
    path: PathBuf,
    /// The path as shown (`/` between folders).
    label: String,
    count: usize,
}

#[derive(Debug, Clone)]
struct FoundLine {
    file: usize,
    line: u32,
    column: u32,
    /// The part of the line shown, tabs as spaces.
    preview: String,
    /// Byte ranges of the matches in `preview`.
    marks: Vec<Range<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The FILES heading.
    Names,
    Name(usize),
    File(usize),
    Match(usize),
}

impl Results {
    #[cfg(test)]
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    #[cfg(test)]
    pub fn name_count(&self) -> usize {
        self.names.len()
    }

    /// More matching lines, below the ones there are: each is cut to the
    /// part around its matches. A file's lines come together.
    fn add(&mut self, matches: Vec<GrepMatch>, matcher: Option<&Regex>) {
        for m in matches {
            if self.files.last().is_none_or(|f| f.path != m.path) {
                self.rows.push(Line::File(self.files.len()));
                self.files.push(FileGroup {
                    label: format::repo_path(&m.path),
                    path: m.path,
                    count: 0,
                });
            }
            let file = self.files.len() - 1;
            self.files[file].count += 1;
            let (preview, marks) = preview(&m.text, matcher, m.column);
            self.rows.push(Line::Match(self.matches.len()));
            self.matches.push(FoundLine {
                file,
                line: m.line,
                column: m.column,
                preview,
                marks,
            });
        }
    }

    /// The files found by path, on top. Called once.
    fn set_names(&mut self, names: Names) {
        self.names_known = true;
        self.names_truncated = names.truncated;
        self.names_partial = names.partial;
        self.names = names.files;
        if !self.names.is_empty() {
            let names = (0..self.names.len()).map(Line::Name);
            self.rows
                .splice(0..0, std::iter::once(Line::Names).chain(names));
        }
    }

    /// The rows above the matching lines' ones.
    fn name_rows(&self) -> usize {
        match self.names.len() {
            0 => 0,
            n => n + 1,
        }
    }

    /// A row the selection can be on: a file found by name or a matching
    /// line (not the headings above them).
    fn is_stop(&self, row: usize) -> bool {
        matches!(self.rows.get(row), Some(Line::Name(_) | Line::Match(_)))
    }

    /// The first stop at or after `row`.
    fn stop_from(&self, row: usize) -> Option<usize> {
        (row..self.rows.len()).find(|&r| self.is_stop(r))
    }
}

/// The files of `files` whose path `re` matches: those matching in the
/// file name, then those matching only in a folder name, each in path
/// order, at most [`NAME_LIMIT`]. `root`: the working tree, where a listed
/// file must still be (tracked files deleted from the disk, submodules and
/// links to folders are left out); `None` in a bare repository.
fn named(list: &FileList, re: &Regex, root: Option<&Path>) -> Names {
    let mut in_name = Vec::new();
    let mut in_folder = Vec::new();
    for path in &list.files {
        let label = format::repo_path(path);
        let marks: Vec<Range<usize>> = re
            .find_iter(&label)
            .filter(|m| !m.is_empty())
            .map(|m| m.range())
            .take(16)
            .collect();
        let Some(last) = marks.last() else {
            continue;
        };
        let name_start = label.rfind('/').map_or(0, |i| i + 1);
        let tier = if last.end > name_start {
            &mut in_name
        } else {
            &mut in_folder
        };
        // One past the limit tells that there were more.
        if tier.len() > NAME_LIMIT {
            continue;
        }
        // A file to open: not gone from the disk, nor a folder (a
        // submodule or a link to a folder; a link to a file is fine).
        if root.is_some_and(|root| !root.join(path).metadata().is_ok_and(|m| m.is_file())) {
            continue;
        }
        tier.push(Named {
            path: path.clone(),
            label,
            marks,
        });
        if in_name.len() > NAME_LIMIT {
            break;
        }
    }
    let mut names = in_name;
    names.extend(in_folder);
    let truncated = names.len() > NAME_LIMIT;
    names.truncate(NAME_LIMIT);
    Names {
        files: names,
        truncated,
        partial: list.truncated,
    }
}

/// The search as a Rust regex, to mark matches in the lines git found.
/// `None` when it is no valid Rust regex (git's dialect differs a little):
/// the line is then marked from git's column only.
pub(crate) fn matcher(pattern: &str, options: Options) -> Option<Regex> {
    let body = if options.regex {
        pattern.to_owned()
    } else {
        regex::escape(pattern)
    };
    let body = if options.whole_word {
        format!(r"\b(?:{body})\b")
    } else {
        body
    };
    RegexBuilder::new(&body)
        .case_insensitive(!options.case_sensitive)
        .build()
        .ok()
}

/// The part of `text` to show and the matches in it: leading blanks
/// dropped, and a long line cut to a window that starts a little before
/// its first match (`…` marks a cut).
fn preview(text: &str, matcher: Option<&Regex>, column: u32) -> (String, Vec<Range<usize>>) {
    let mut marks: Vec<Range<usize>> = matcher
        .map(|re| {
            re.find_iter(text)
                .filter(|m| !m.is_empty())
                .map(|m| m.range())
                .take(64)
                .collect()
        })
        .unwrap_or_default();
    if marks.is_empty() {
        // Git's column: where the first match starts (length unknown).
        let start = floor_char(text, (column as usize).saturating_sub(1));
        let end = text[start..]
            .char_indices()
            .nth(1)
            .map_or(text.len(), |(i, _)| start + i);
        if start < end {
            marks.push(start..end);
        }
    }
    let lead = text.len() - text.trim_start().len();
    let first = marks.first().map_or(lead, |m| m.start).max(lead);
    let before = text[lead..first].chars().count();
    let from = if before > LEAD_CHARS {
        let skip = before - LEAD_CHARS / 2;
        lead + text[lead..]
            .char_indices()
            .nth(skip)
            .map_or(text.len() - lead, |(i, _)| i)
    } else {
        lead
    };
    let to = text[from..]
        .char_indices()
        .nth(PREVIEW_CHARS)
        .map_or(text.len(), |(i, _)| from + i);
    let ellipsis = if from > lead { "…" } else { "" };
    let mut shown = String::with_capacity(to - from + 4);
    shown.push_str(ellipsis);
    // One byte for one byte: the ranges stay valid.
    shown.extend(
        text[from..to]
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c }),
    );
    if to < text.len() {
        shown.push('…');
    }
    let shift = ellipsis.len();
    let marks = marks
        .into_iter()
        .filter(|m| m.end > from && m.start < to)
        .map(|m| (m.start.max(from) - from + shift)..(m.end.min(to) - from + shift))
        .collect();
    (shown, marks)
}

fn floor_char(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// `1 match`, `3 matches` (`format::count` adds a plain `s`).
fn match_count(n: usize) -> String {
    if n == 1 {
        "1 match".to_owned()
    } else {
        format!("{n} matches")
    }
}

/// The file mask as git pathspecs: comma-separated, `!x` leaves `x` out.
pub fn pathspecs(mask: &str) -> Vec<String> {
    mask.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.strip_prefix('!') {
            Some(rest) => format!(":!{}", rest.trim_start()),
            None => s.to_owned(),
        })
        .collect()
}

/// A search for the app to run with the tab's repository ([`search`]).
#[derive(Debug, Clone)]
pub struct Request {
    pub generation: u64,
    query: GrepQuery,
    options: Options,
    cancel: CancellationToken,
    files: Files,
}

/// What a running search found so far.
#[derive(Debug, Clone)]
pub struct Found {
    pub results: Arc<Results>,
    /// The search ended: there is no more.
    pub done: bool,
}

/// Waits for the typing pause, then runs `request` (cancelled by a newer
/// one). Answers while git still searches: files and lines are shown as
/// they are found, in path order, so later ones only go below. The files
/// found by name go on top whenever they are known.
pub fn search(repo: Repository, request: Request) -> Task<(u64, Result<Found, String>)> {
    let generation = request.generation;
    let stream = iced::stream::channel(
        4,
        async move |mut out: iced::futures::channel::mpsc::Sender<_>| {
            tokio::select! {
                () = request.cancel.cancelled() => return,
                () = tokio::time::sleep(DELAY) => {}
            }
            let last = run(&repo, request, &mut out).await;
            let _ = out.send(last).await;
        },
    );
    Task::run(stream, move |found| (generation, found))
}

/// Sends what is found meanwhile to `out`; the answer is the last one.
async fn run(
    repo: &Repository,
    request: Request,
    out: &mut iced::futures::channel::mpsc::Sender<Result<Found, String>>,
) -> Result<Found, String> {
    let Request {
        query,
        options,
        cancel,
        files,
        ..
    } = request;
    let matcher = matcher(&query.pattern, options);
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let grep = repo.grep(&query, cancel, Some(sender));
    let names = names(repo, &query.paths, files, matcher.clone());
    tokio::pin!(grep, names);
    let mut results = Results::default();
    let mut ended = false;
    // When to show what came since the last time.
    let mut due: Option<Instant> = None;
    let mut pause = FIRST_PAUSE;
    while !(ended && results.names_known) {
        let news = tokio::select! {
            biased;
            Some(matches) = batches.recv() => {
                results.add(matches, matcher.as_ref());
                true
            }
            result = &mut grep, if !ended => {
                results.truncated = result.map_err(|e| e.to_string())?.truncated;
                ended = true;
                false
            }
            names = &mut names, if !results.names_known => {
                results.set_names(names);
                !results.names.is_empty()
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                let results = Arc::new(results.clone());
                let _ = out.send(Ok(Found { results, done: false })).await;
                due = None;
                pause = NEXT_PAUSE;
                false
            }
        };
        if news && due.is_none() {
            due = Some(Instant::now() + pause);
        }
    }
    while let Ok(matches) = batches.try_recv() {
        results.add(matches, matcher.as_ref());
    }
    Ok(Found {
        results: Arc::new(results),
        done: true,
    })
}

/// The files to look for names in, read once for all the searches that
/// share it.
type Files = Arc<OnceCell<Arc<FileList>>>;

/// The files whose path `matcher` matches. They are extra: when they
/// cannot be listed, the lines found stay.
async fn names(repo: &Repository, paths: &[String], files: Files, matcher: Option<Regex>) -> Names {
    let Some(matcher) = matcher else {
        return Names::default();
    };
    // On its own: typing cancels this search, but the next one needs the
    // same list. Started over each time, a slow listing would never end.
    let listing = {
        let (repo, paths) = (repo.clone(), paths.to_vec());
        tokio::spawn(async move {
            let read = async || {
                let list = repo.searched_files(&paths, CancellationToken::new());
                list.await.map(Arc::new)
            };
            files.get_or_try_init(read).await.cloned()
        })
    };
    let list = match listing.await {
        Ok(Ok(list)) => list,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "find in files: listing files failed");
            return Names::default();
        }
        Err(e) => {
            tracing::warn!(error = %e, "find in files: listing files failed");
            return Names::default();
        }
    };
    let root = (!repo.handle().is_bare()).then(|| repo.cwd().to_path_buf());
    // It looks at every path.
    tokio::task::spawn_blocking(move || named(&list, &matcher, root.as_deref()))
        .await
        .unwrap_or_default()
}

/// Where a picked match is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    /// 1-based; `None`: the file's top (a file found by name).
    pub line: Option<u32>,
    /// 1-based byte offset of the first match in the line.
    pub column: u32,
    /// The text to search for in the opened file: the query, unless it is
    /// a regular expression (the file's search takes plain text only).
    pub find: Option<String>,
}

#[derive(Debug, Default)]
pub struct State {
    query: String,
    mask: String,
    options: Options,
    generation: u64,
    cancel: Option<CancellationToken>,
    results: Arc<Results>,
    /// A search for the current query is running.
    pending: bool,
    /// The results on screen answer an older query.
    stale: bool,
    /// The files last looked at by name, and the mask they are of.
    files: Option<(Vec<String>, Files)>,
    error: Option<String>,
    /// The selected row (a file found by name or a matching line).
    selected: Option<usize>,
    /// The user picked a row or moved to it.
    moved: bool,
    /// The row to select and the scroll to keep when the same search
    /// comes back ([`Self::refresh`]).
    keep: Option<(usize, ScrollPos)>,
    scroll: ScrollPos,
    /// The input method is composing (its ⏎ / ↑↓ are its own).
    pub composing: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Query(String),
    Mask(String),
    Toggle(Toggle),
    Activate(usize),
    RightClick(usize),
    Scrolled(ScrollPos),
    Retry,
    Close,
    /// Menu actions on a file.
    CopyPath(PathBuf),
    Reveal(PathBuf),
    Editor(PathBuf),
}

#[derive(Debug)]
pub enum Output {
    /// Run this search (see [`search`]).
    Search(Request),
    Open(Target),
    /// The file (relative to the working tree) in the external editor.
    Editor(PathBuf),
    Reveal(PathBuf),
    Copy(String),
    Menu(Menu<Message>),
    Close,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
    }
}

pub fn row_height(t: &Tokens) -> f32 {
    t.row(1.5)
}

impl State {
    #[cfg(test)]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Starts over with `query` (⌘⇧F on selected text).
    /// Whether that is another text than before.
    pub fn set_query(&mut self, query: String) -> bool {
        let other = self.query != query;
        self.query = query;
        other
    }

    #[cfg(test)]
    pub fn options(&self) -> Options {
        self.options
    }

    #[cfg(test)]
    pub fn results(&self) -> &Results {
        &self.results
    }

    #[cfg(test)]
    pub fn is_searching(&self) -> bool {
        self.pending
    }

    #[cfg(test)]
    fn rows_selected(&self) -> Option<Line> {
        self.selected.map(|row| self.results.rows[row])
    }

    /// A new search for the current text, mask and options; `None` (and
    /// no results) when there is nothing to search for.
    pub fn restart(&mut self) -> Option<Request> {
        self.keep = None;
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.generation = self.generation.wrapping_add(1);
        self.error = None;
        if self.query.is_empty() {
            self.pending = false;
            self.stale = false;
            self.results = Arc::default();
            self.selected = None;
            return None;
        }
        self.pending = true;
        self.stale = true;
        let paths = pathspecs(&self.mask);
        let files = self.files_of(&paths);
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        Some(Request {
            generation: self.generation,
            query: GrepQuery {
                pattern: self.query.clone(),
                case_sensitive: self.options.case_sensitive,
                whole_word: self.options.whole_word,
                regex: self.options.regex,
                paths,
            },
            options: self.options,
            cancel,
            files,
        })
    }

    /// The list for searches in `paths`: the last one while it holds.
    fn files_of(&mut self, paths: &[String]) -> Files {
        match &self.files {
            Some((of, files)) if of == paths => files.clone(),
            _ => {
                let files = Files::default();
                self.files = Some((paths.to_vec(), files.clone()));
                files
            }
        }
    }

    /// Files may have come or gone: the next search lists them again.
    pub fn files_changed(&mut self) {
        self.files = None;
    }

    /// `list` is every file there is now: no need to read it again.
    pub fn know_files(&mut self, list: Arc<FileList>) {
        if self.files.is_none() {
            self.files = Some((Vec::new(), Arc::new(OnceCell::new_with(Some(list)))));
        }
    }

    /// Stops a running search (the window closed): its results would
    /// answer a search nobody waits for.
    pub fn pause(&mut self) {
        // Not kept in memory for a closed window.
        self.files = None;
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        if self.pending {
            self.generation = self.generation.wrapping_add(1);
            self.pending = false;
        }
    }

    /// Takes what search `generation` found (more may come until it is
    /// done); an older search's is dropped. The first match is selected.
    /// True when the list has to be scrolled to where it is now
    /// ([`Self::reshown`]).
    pub fn found(&mut self, generation: u64, found: Result<Found, String>, t: &Tokens) -> bool {
        if generation != self.generation || !self.pending {
            return false;
        }
        let Found { results, done } = match found {
            Ok(found) => found,
            Err(error) => {
                self.pending = false;
                self.stale = false;
                self.cancel = None;
                self.results = Arc::default();
                self.selected = None;
                self.error = Some(error);
                return true;
            }
        };
        if let Some((row, _)) = self.keep
            && !done
            && !(results.names_known && results.rows.len() > row + KEEP_ROWS)
        {
            // The row to come back to is not there yet.
            return false;
        }
        if done {
            self.pending = false;
            self.cancel = None;
        }
        let first = std::mem::take(&mut self.stale);
        let above = results.name_rows() - if first { 0 } else { self.results.name_rows() };
        let scroll = if first {
            let (row, scroll) = self.keep.take().unwrap_or_default();
            self.selected = results.stop_from(row).or_else(|| results.stop_from(0));
            self.scroll = scroll;
            self.moved = false;
            true
        } else if above > 0 && !self.moved && self.scroll.offset <= 0.0 {
            // The files found by name came late: they are first.
            self.selected = results.stop_from(0);
            true
        } else {
            // Rows came above the one the user is on: it stays where it is.
            self.selected = self.selected.map(|row| row + above);
            self.scroll.offset += above as f32 * row_height(t);
            above > 0
        };
        self.results = results;
        scroll
    }

    /// Rows can be picked: they answer the current query.
    fn ready(&self) -> bool {
        !self.stale && self.error.is_none()
    }

    /// ↑/↓/Page/Home/End over the matching lines; the task scrolls the
    /// selection into view.
    pub fn move_by<M: Send + 'static>(&mut self, key: Key, t: &Tokens) -> Task<M> {
        if !self.ready() {
            return Task::none();
        }
        let results = &self.results;
        let h = row_height(t);
        let Some(next) = nav::step_to(
            self.selected,
            results.rows.len(),
            key,
            nav::page(self.scroll, h),
            |row| results.is_stop(row),
        ) else {
            return Task::none();
        };
        if !results.is_stop(next) {
            return Task::none();
        }
        self.selected = Some(next);
        self.moved = true;
        // The heading above a group's first row comes into view too.
        let top = if results.is_stop(next.wrapping_sub(1)) {
            next
        } else {
            next.saturating_sub(1)
        };
        Task::batch([
            nav::reveal(LIST_ID, self.scroll, top, h),
            nav::reveal(LIST_ID, self.scroll, next, h),
        ])
    }

    /// The window is drawn again (reopened, or back from the opened file):
    /// its list starts at the top, so it is scrolled back to where it was,
    /// then to the selected row.
    pub fn reshown<M: Send + 'static>(&self, t: &Tokens) -> Task<M> {
        let reveal = self.selected.map_or_else(Task::none, |row| {
            nav::reveal(LIST_ID, self.scroll, row, row_height(t))
        });
        Task::batch([nav::scroll_y(LIST_ID, self.scroll.offset), reveal])
    }

    /// The same search again (files may have changed): the selection stays
    /// about where it is.
    pub fn refresh(&mut self) -> Option<Request> {
        let keep = self.selected.map(|row| (row, self.scroll));
        let request = self.restart();
        self.keep = keep;
        request
    }

    /// What `row` opens; on a heading, the first row under it.
    fn target(&self, row: usize) -> Option<Target> {
        let row = self.results.stop_from(row)?;
        match self.results.rows[row] {
            Line::Name(i) => Some(Target {
                path: self.results.names[i].path.clone(),
                line: None,
                column: 0,
                find: None,
            }),
            Line::Match(i) => {
                let found = &self.results.matches[i];
                Some(Target {
                    path: self.results.files[found.file].path.clone(),
                    line: Some(found.line),
                    column: found.column,
                    find: (!self.options.regex).then(|| self.query.clone()),
                })
            }
            Line::Names | Line::File(_) => None,
        }
    }

    /// The selected match, for ⏎ / ⌘⏎.
    pub fn selected_target(&self) -> Option<Target> {
        self.ready().then(|| self.target(self.selected?)).flatten()
    }

    fn search_again(&mut self) -> Update<Message, Output> {
        match self.restart() {
            Some(request) => Update::output(Output::Search(request)),
            None => Update::none(),
        }
    }

    fn menu(&self, target: &Target) -> Menu<Message> {
        let path = target.path.clone();
        Menu {
            title: format::repo_path(&path),
            entries: vec![
                Entry::item(
                    'o',
                    "open",
                    match target.line {
                        Some(line) => format!("show line {line} of this file"),
                        None => "show this file".to_owned(),
                    },
                    Message::Activate(self.selected.unwrap_or_default()),
                )
                .shortcut("⏎"),
                Entry::item(
                    'x',
                    context_menu::OPEN_IN_EDITOR,
                    "this file in your external editor",
                    Message::Editor(path.clone()),
                )
                .shortcut("⌘⏎"),
                Entry::item(
                    'f',
                    format!("reveal in {}", crate::platform::FILE_MANAGER),
                    "show the file in its folder",
                    Message::Reveal(path.clone()),
                ),
                Entry::item(
                    'y',
                    "copy path",
                    "the file's path in the repository",
                    Message::CopyPath(path),
                ),
            ],
        }
    }
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Query(query) => {
                if query == self.query {
                    return Update::none();
                }
                self.query = query;
                self.search_again()
            }
            Message::Mask(mask) => {
                if mask == self.mask {
                    return Update::none();
                }
                self.mask = mask;
                self.search_again()
            }
            Message::Toggle(toggle) => {
                self.options.flip(toggle);
                self.search_again()
            }
            Message::Retry => self.search_again(),
            Message::Activate(row) => {
                if !self.ready() {
                    return Update::none();
                }
                match self.target(row) {
                    Some(target) => {
                        self.selected = self.results.stop_from(row);
                        self.moved = true;
                        Update::output(Output::Open(target))
                    }
                    None => Update::none(),
                }
            }
            Message::RightClick(row) => {
                if !self.ready() {
                    return Update::none();
                }
                let Some(target) = self.target(row) else {
                    return Update::none();
                };
                self.selected = self.results.stop_from(row);
                self.moved = true;
                Update::output(Output::Menu(self.menu(&target)))
            }
            Message::Scrolled(pos) => {
                self.scroll = pos;
                Update::none()
            }
            Message::CopyPath(path) => Update::output(Output::Copy(format::repo_path(&path))),
            Message::Reveal(path) => Update::output(Output::Reveal(path)),
            Message::Editor(path) => Update::output(Output::Editor(path)),
            Message::Close => Update::output(Output::Close),
        }
    }

    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let accent = t.accent();
        let toggle = |label: &str, on: bool, which: Toggle, what: &str, key: &str| {
            let state = if on { "on" } else { "off" };
            widgets::tip(
                t,
                widgets::text_button_with_color(
                    t,
                    label,
                    None,
                    if on { accent } else { t.dim },
                    Some(Message::Toggle(which)),
                ),
                format!("{what}: {state}  {key}"),
            )
        };
        let o = self.options;
        let input = row![
            widgets::glyph(t, "❯", accent),
            withhold(
                text_input("text to find in every file…", &self.query)
                    .id(INPUT_ID)
                    .on_input(Message::Query)
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .padding(t.pad(4.0, 4.0))
                    .width(Length::Fill)
                    .style(style::field_input(t)),
            ),
            toggle("Aa", o.case_sensitive, Toggle::Case, "match case", "⌥⌘C"),
            toggle("ab", o.whole_word, Toggle::Word, "whole words", "⌥⌘W"),
            toggle(".*", o.regex, Toggle::Regex, "regular expression", "⌥⌘R"),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let mask = row![
            dim(t, "in").width(Length::Fixed(t.glyph_width().max(t.cols(2)))),
            withhold(
                text_input(
                    "file mask: *.rs, src/, !tests/ — empty: every file  (⇥)",
                    &self.mask,
                )
                .id(MASK_ID)
                .on_input(Message::Mask)
                .font(widgets::text_font(t))
                .size(t.small())
                .padding(t.pad(3.0, 3.0))
                .width(Length::Fill)
                .style(style::field_input(t)),
            ),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);

        let results = &self.results;
        let list: Element<'a, Message> = if let Some(error) = &self.error {
            column![
                colored(t, format!("✗ {error}"), t.error()),
                widgets::text_button(t, "Retry", None, Some(Message::Retry)),
            ]
            .spacing(8)
            .into()
        } else if results.rows.is_empty() {
            let hint = if self.query.is_empty() {
                "type to search the text of every file in the working tree".to_owned()
            } else if self.pending {
                "Searching…".to_owned()
            } else if self.mask.trim().is_empty() {
                "no matches in the working tree".to_owned()
            } else {
                "no matches in the files of this mask".to_owned()
            };
            widgets::empty_hint(t, hint)
        } else {
            virtual_list(
                LIST_ID,
                results.rows.len(),
                row_height(t),
                0.0,
                self.scroll,
                move |row| self.row_view(t, row),
                Message::Scrolled,
            )
        };

        let keys = "↑↓ move · ⏎ open · ⌘⏎ editor · ⇥ file mask · esc close";
        let footer = if self.stale && !results.rows.is_empty() {
            "Searching… · esc close".to_owned()
        } else if results.rows.is_empty() || self.error.is_some() {
            "⌥⌘C match case · ⌥⌘W whole words · ⌥⌘R regex · esc close".to_owned()
        } else {
            let mut found = format!(
                "{} in {}",
                match_count(results.matches.len()),
                format::count(results.files.len() as u64, "file")
            );
            if !results.names.is_empty() {
                let names = format::count(results.names.len() as u64, "file");
                found = format!("{names} by name · {found}");
            }
            if results.names_partial {
                let looked = gf_git::FILE_LIST_LIMIT;
                found = format!("{found} · names: only {looked} files, use a file mask");
            }
            if self.pending {
                format!("{found} so far · searching… · {keys}")
            } else if results.truncated {
                format!("first {found} · narrow your search · {keys}")
            } else {
                format!("{found} · {keys}")
            }
        };
        let footer = dim(t, footer).wrapping(iced::widget::text::Wrapping::Word);

        let header = row![
            widgets::window_title(t, &t.title("FIND IN FILES"), accent),
            dim(t, "working tree"),
            space().width(Length::Fill),
            widgets::icon_button(t, "×", t.dim, "close  esc", Message::Close),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);

        let body = column![
            header,
            input,
            mask,
            container(list).height(Length::Fill),
            footer
        ]
        .spacing(8)
        .height(Length::Fill);
        let border = if self.error.is_some() {
            t.error()
        } else {
            accent
        };
        let window = container(body)
            .padding(t.window_pad())
            .width(Length::Fill)
            .max_width(t.cols(150))
            .height(Length::Fill)
            .style(style::modal(t, border));
        // Clicks in the margins reach the dimmed backdrop (closes).
        container(iced::widget::opaque(window))
            .padding(Padding::from([32, 48]))
            .center_x(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

impl State {
    fn row_view<'a>(&'a self, t: &'a Tokens, row: usize) -> Element<'a, Message> {
        let results = &self.results;
        let ready = self.ready();
        let fg = if ready { t.fg } else { t.dim };
        let accent = if ready { t.accent() } else { t.dim };
        let line: Element<'a, Message> = match results.rows[row] {
            Line::Names => {
                let count = if results.names_truncated {
                    format!("first {}", results.names.len())
                } else {
                    results.names.len().to_string()
                };
                row![
                    widgets::code(t, t.title("FILES"))
                        .color(if ready { t.accent() } else { t.dim })
                        .width(Length::Fill),
                    dim(t, count),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .into()
            }
            Line::Name(i) => {
                let named = &results.names[i];
                let selected = ready && self.selected == Some(row);
                let split = named.label.rfind('/').map_or(0, |i| i + 1);
                let name_color = if ready { t.branch() } else { t.dim };
                row![
                    widgets::current_mark(t, selected),
                    marked(
                        t,
                        &named.label,
                        split..named.label.len(),
                        &named.marks,
                        name_color,
                        accent
                    ),
                    container(marked(
                        t,
                        &named.label,
                        0..split,
                        &named.marks,
                        t.dim,
                        accent
                    ))
                    .width(Length::Fill)
                    .clip(true),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .into()
            }
            Line::File(file) => {
                let group = &results.files[file];
                let (folder, name) = match group.label.rsplit_once('/') {
                    Some((folder, name)) => (format!("{folder}/"), name),
                    None => (String::new(), group.label.as_str()),
                };
                row![
                    widgets::code(t, name).color(if ready { t.branch() } else { t.dim }),
                    widgets::code(t, folder)
                        .color(t.dim)
                        .width(Length::Fill)
                        .wrapping(iced::widget::text::Wrapping::None),
                    dim(t, group.count.to_string()),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .into()
            }
            Line::Match(i) => {
                let found = &results.matches[i];
                let selected = ready && self.selected == Some(row);
                let mut text = Row::new().spacing(0);
                let mut at = 0;
                for mark in &found.marks {
                    if mark.start > at {
                        text = text.push(
                            widgets::code(t, &found.preview[at..mark.start])
                                .color(fg)
                                .wrapping(iced::widget::text::Wrapping::None),
                        );
                    }
                    text = text.push(
                        widgets::code(t, &found.preview[mark.clone()])
                            .color(accent)
                            .wrapping(iced::widget::text::Wrapping::None),
                    );
                    at = mark.end;
                }
                if at < found.preview.len() {
                    text = text.push(
                        widgets::code(t, &found.preview[at..])
                            .color(fg)
                            .wrapping(iced::widget::text::Wrapping::None),
                    );
                }
                row![
                    widgets::current_mark(t, selected),
                    widgets::code(t, format!("{:>w$}", found.line, w = NUMBER_COLS - 1))
                        .color(t.dim)
                        .width(Length::Fixed(t.cols(NUMBER_COLS))),
                    container(text).width(Length::Fill).clip(true),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center)
                .into()
            }
        };
        let selected = ready && self.selected == Some(row);
        let content = container(line)
            .height(Length::Fill)
            .align_y(iced::Alignment::Center);
        let button = iced::widget::button(content)
            .width(Length::Fill)
            .height(Length::Fixed(row_height(t)))
            .padding(t.pad_x(6.0))
            .style(style::row_button(t, selected))
            .on_press_maybe(ready.then_some(Message::Activate(row)));
        mouse_area(button)
            .on_right_press(Message::RightClick(row))
            .into()
    }
}

/// The `part` of `text`, its parts within `marks` in `accent`, the rest in
/// `base`.
fn marked<'a>(
    t: &Tokens,
    text: &'a str,
    part: Range<usize>,
    marks: &[Range<usize>],
    base: iced::Color,
    accent: iced::Color,
) -> Row<'a, Message> {
    let piece = |range: Range<usize>, color| {
        widgets::code(t, &text[range])
            .color(color)
            .wrapping(iced::widget::text::Wrapping::None)
    };
    let mut out = Row::new().spacing(0);
    let mut at = part.start;
    for mark in marks {
        let (start, end) = (mark.start.max(part.start), mark.end.min(part.end));
        if start >= end {
            continue;
        }
        if start > at {
            out = out.push(piece(at..start, base));
        }
        out = out.push(piece(start..end, accent));
        at = end;
    }
    if at < part.end {
        out = out.push(piece(at..part.end, base));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use gf_git::GrepMatch;

    fn grep(lines: &[(&str, u32, u32, &str)]) -> Vec<GrepMatch> {
        lines
            .iter()
            .map(|&(path, line, column, text)| GrepMatch {
                path: path.into(),
                line,
                column,
                text: text.into(),
            })
            .collect()
    }

    /// What a search ends with.
    fn prepare(
        matches: Vec<GrepMatch>,
        files: Vec<PathBuf>,
        pattern: &str,
        options: Options,
        root: Option<&Path>,
    ) -> Results {
        let matcher = matcher(pattern, options);
        let mut out = Results::default();
        out.add(matches, matcher.as_ref());
        let list = FileList {
            files,
            truncated: false,
        };
        out.set_names(named(&list, &matcher.unwrap(), root));
        out
    }

    /// The whole answer to a search; whether it was taken.
    fn found(state: &mut State, generation: u64, result: Result<Arc<Results>, String>) -> bool {
        let found = result.map(|results| Found {
            results,
            done: true,
        });
        state.found(generation, found, &crate::theme::preset("dark"))
    }

    /// What a search found so far.
    fn so_far(state: &mut State, generation: u64, results: Results) -> bool {
        let found = Found {
            results: Arc::new(results),
            done: false,
        };
        state.found(generation, Ok(found), &crate::theme::preset("dark"))
    }

    fn searched(state: &mut State, query: &str) -> u64 {
        state.query = query.into();
        state.restart().unwrap().generation
    }

    fn sample() -> Arc<Results> {
        Arc::new(prepare(
            grep(&[
                ("a.rs", 3, 5, "    needle();"),
                ("a.rs", 9, 1, "needle"),
                ("src/b.rs", 1, 4, "// Needle and needle"),
            ]),
            Vec::new(),
            "needle",
            Options::default(),
            None,
        ))
    }

    fn by_name(files: &[&str], pattern: &str, options: Options) -> Results {
        prepare(
            grep(&[("src/x.rs", 1, 1, pattern)]),
            files.iter().map(PathBuf::from).collect(),
            pattern,
            options,
            None,
        )
    }

    fn labels(r: &Results) -> Vec<&str> {
        r.names.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn matches_are_grouped_by_file_with_marks_in_the_shown_text() {
        let r = sample();
        assert_eq!(
            r.rows,
            [
                Line::File(0),
                Line::Match(0),
                Line::Match(1),
                Line::File(1),
                Line::Match(2)
            ]
        );
        assert_eq!(r.files[0].count, 2);
        assert_eq!(r.files[1].label, "src/b.rs");
        let first = &r.matches[0];
        assert_eq!(first.preview, "needle();", "leading blanks dropped");
        assert_eq!(first.marks, vec![Range { start: 0, end: 6 }]);
        // Case-insensitive by default: both words are marked.
        let both = &r.matches[2];
        assert_eq!(
            both.marks
                .iter()
                .map(|m| &both.preview[m.clone()])
                .collect::<Vec<_>>(),
            ["Needle", "needle"]
        );
    }

    #[test]
    fn a_long_line_is_cut_around_its_first_match() {
        let text = format!("{}needle{}", "x".repeat(500), "y".repeat(500));
        let (shown, marks) = preview(&text, matcher("needle", Options::default()).as_ref(), 501);
        assert!(shown.starts_with('…') && shown.ends_with('…'));
        assert_eq!(&shown[marks[0].clone()], "needle");
        assert!(shown.chars().count() <= PREVIEW_CHARS + 2);
        // Before the match: about half the lead, so it is not at the edge.
        let before = shown[..marks[0].start].chars().count();
        assert_eq!(before, 1 + LEAD_CHARS / 2);
    }

    #[test]
    fn options_change_what_is_marked() {
        let text = "Needle needles needle";
        let marks = |o: Options, pattern: &str| {
            let (shown, marks) = preview(text, matcher(pattern, o).as_ref(), 1);
            marks
                .into_iter()
                .map(|m| shown[m].to_owned())
                .collect::<Vec<_>>()
        };
        let case = Options {
            case_sensitive: true,
            ..Options::default()
        };
        assert_eq!(marks(case, "needle"), ["needle", "needle"]);
        let word = Options {
            whole_word: true,
            ..Options::default()
        };
        assert_eq!(marks(word, "needle"), ["Needle", "needle"]);
        let regex = Options {
            regex: true,
            case_sensitive: true,
            ..Options::default()
        };
        assert_eq!(marks(regex, "ne+dles?$"), ["needle"]);
        // Literal: `.` is a dot, not any character.
        let (shown, marks) = preview("ab.c abxc", matcher("b.c", Options::default()).as_ref(), 2);
        assert_eq!(
            marks.into_iter().map(|m| &shown[m]).collect::<Vec<_>>(),
            ["b.c"]
        );
    }

    #[test]
    fn an_unknown_regex_falls_back_to_gits_column() {
        // `[[:<:]]` is no Rust regex; git found the line at column 3.
        let (shown, marks) = preview(
            "a needle",
            matcher(
                "[[:<:]]needle",
                Options {
                    regex: true,
                    ..Options::default()
                },
            )
            .as_ref(),
            3,
        );
        assert_eq!(&shown[marks[0].clone()], "n");
    }

    #[test]
    fn files_matching_by_path_come_first_name_matches_before_folder_ones() {
        let files = [
            "docs/a.md",
            "needle/mod.rs",
            "src/Needle.rs",
            "src/haystack.rs",
            "tests/needle_test.rs",
        ];
        let r = by_name(&files, "needle", Options::default());
        assert_eq!(
            labels(&r),
            ["src/Needle.rs", "tests/needle_test.rs", "needle/mod.rs"]
        );
        // The heading and the files, then the content matches.
        assert_eq!(
            r.rows[..5],
            [
                Line::Names,
                Line::Name(0),
                Line::Name(1),
                Line::Name(2),
                Line::File(0)
            ]
        );
        assert_eq!(r.names[0].marks, vec![Range { start: 4, end: 10 }]);
        assert_eq!(r.names[2].marks, vec![Range { start: 0, end: 6 }]);

        let case = Options {
            case_sensitive: true,
            ..Options::default()
        };
        assert_eq!(
            labels(&by_name(&files, "needle", case)),
            ["tests/needle_test.rs", "needle/mod.rs"]
        );
        let word = Options {
            whole_word: true,
            ..Options::default()
        };
        assert_eq!(
            labels(&by_name(&files, "needle", word)),
            ["src/Needle.rs", "needle/mod.rs"]
        );
        let regex = Options {
            regex: true,
            ..Options::default()
        };
        assert_eq!(
            labels(&by_name(&files, r"^src/.*\.rs$", regex)),
            ["src/Needle.rs", "src/haystack.rs"]
        );
    }

    #[test]
    fn file_names_stop_at_the_limit_and_skip_what_cannot_be_opened() {
        let files: Vec<String> = (0..NAME_LIMIT + 5).map(|i| format!("n{i:03}.rs")).collect();
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        let r = by_name(&refs, "n", Options::default());
        assert_eq!(r.names.len(), NAME_LIMIT);
        assert!(r.names_truncated);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kept.rs"), "").unwrap();
        // A submodule or a link to a folder: listed by git, not a file.
        std::fs::create_dir(dir.path().join("module.rs")).unwrap();
        let r = prepare(
            Vec::new(),
            vec!["gone.rs".into(), "kept.rs".into(), "module.rs".into()],
            ".rs",
            Options::default(),
            Some(dir.path()),
        );
        assert_eq!(labels(&r), ["kept.rs"]);
        assert!(!r.names_truncated);
    }

    #[test]
    fn a_file_found_by_name_is_selected_first_and_opens_at_its_top() {
        let mut state = State::default();
        let generation = searched(&mut state, "needle");
        let results = by_name(&["src/needle.rs"], "needle", Options::default());
        assert!(found(&mut state, generation, Ok(Arc::new(results))));
        assert_eq!(state.selected, Some(1));
        match state.update(Message::Activate(1)).output {
            Some(Output::Open(target)) => {
                assert_eq!(target.path, PathBuf::from("src/needle.rs"));
                assert_eq!(target.line, None);
                assert_eq!(target.find, None);
            }
            other => panic!("expected an open, got {other:?}"),
        }
        // ↓ goes from the file list to the matching lines.
        let t = crate::theme::preset("dark");
        let _ = state.move_by::<()>(Key::Down, &t);
        assert_eq!(state.rows_selected(), Some(Line::Match(0)));
        let _ = state.move_by::<()>(Key::Up, &t);
        assert_eq!(state.rows_selected(), Some(Line::Name(0)));
    }

    #[test]
    fn match_counts_read_as_english() {
        assert_eq!(match_count(1), "1 match");
        assert_eq!(match_count(3), "3 matches");
    }

    #[test]
    fn masks_become_pathspecs() {
        assert_eq!(
            pathspecs(" *.rs, src/ ,, !tests/,! docs"),
            ["*.rs", "src/", ":!tests/", ":!docs"]
        );
        assert!(pathspecs("  ").is_empty());
    }

    #[test]
    fn only_the_newest_search_is_taken_and_older_results_cannot_be_picked() {
        let mut state = State::default();
        let old = searched(&mut state, "nee");
        let new = searched(&mut state, "needle");
        assert!(!found(&mut state, old, Ok(sample())), "an older search");
        assert!(state.results.rows.is_empty());
        assert!(found(&mut state, new, Ok(sample())));
        assert_eq!(state.selected, Some(1), "the first match, not the file");
        assert!(
            !found(&mut state, new, Ok(Arc::default())),
            "answered already"
        );

        // Typing again: the rows stay, but ⏎ waits for the new results.
        let update = state.update(Message::Query("needles".into()));
        assert!(matches!(update.output, Some(Output::Search(_))));
        assert_eq!(state.results.rows.len(), 5);
        assert!(state.selected_target().is_none());
        assert!(state.update(Message::Activate(1)).output.is_none());
    }

    #[test]
    fn clearing_the_text_clears_the_results_without_searching() {
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        found(&mut state, g, Ok(sample()));
        let update = state.update(Message::Query(String::new()));
        assert!(update.output.is_none());
        assert!(state.results.rows.is_empty());
        assert!(!state.is_searching());
    }

    #[test]
    fn arrows_skip_file_rows_and_enter_opens_the_match() {
        let t = crate::theme::preset("dark");
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        found(&mut state, g, Ok(sample()));
        let _ = state.move_by::<()>(Key::Down, &t);
        assert_eq!(state.selected, Some(2));
        let _ = state.move_by::<()>(Key::Down, &t);
        assert_eq!(state.selected, Some(4), "over src/b.rs's row");
        let _ = state.move_by::<()>(Key::Down, &t);
        assert_eq!(state.selected, Some(4), "stays on the last match");
        let _ = state.move_by::<()>(Key::Home, &t);
        assert_eq!(state.selected, Some(1));
        assert_eq!(
            state.selected_target(),
            Some(Target {
                path: "a.rs".into(),
                line: Some(3),
                column: 5,
                find: Some("needle".into()),
            })
        );
        // A file's row opens its first match.
        let update = state.update(Message::Activate(3));
        match update.output {
            Some(Output::Open(target)) => {
                assert_eq!(target.path.as_path(), std::path::Path::new("src/b.rs"));
                assert_eq!(target.line, Some(1));
            }
            other => panic!("expected Open, got {other:?}"),
        }
        assert_eq!(state.selected, Some(4));
    }

    #[test]
    fn a_regex_search_opens_the_file_without_searching_in_it() {
        let mut state = State::default();
        let _ = state.update(Message::Toggle(Toggle::Regex));
        let g = searched(&mut state, "ne+dle");
        assert!(found(&mut state, g, Ok(sample())));
        assert_eq!(state.selected_target().unwrap().find, None);
    }

    #[test]
    fn options_and_mask_search_again_with_the_same_text() {
        let mut state = State::default();
        let _ = searched(&mut state, "needle");
        let update = state.update(Message::Toggle(Toggle::Case));
        let Some(Output::Search(request)) = update.output else {
            panic!("expected a search");
        };
        assert!(request.query.case_sensitive);
        let update = state.update(Message::Mask("*.rs, !tests/".into()));
        let Some(Output::Search(request)) = update.output else {
            panic!("expected a search");
        };
        assert_eq!(request.query.paths, ["*.rs", ":!tests/"]);
        assert_eq!(request.query.pattern, "needle");
    }

    #[test]
    fn an_error_is_shown_and_retry_searches_again() {
        let mut state = State::default();
        let g = searched(&mut state, "(");
        assert!(found(&mut state, g, Err("parentheses not balanced".into())));
        assert!(state.selected_target().is_none());
        assert!(matches!(
            state.update(Message::Retry).output,
            Some(Output::Search(_))
        ));
    }

    #[test]
    fn closing_stops_the_running_search() {
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        let cancel = state.cancel.clone().unwrap();
        state.pause();
        assert!(cancel.is_cancelled());
        assert!(!found(&mut state, g, Ok(sample())));
    }

    fn lines(range: std::ops::Range<u32>) -> Vec<GrepMatch> {
        range
            .map(|line| GrepMatch {
                path: "a.rs".into(),
                line,
                column: 1,
                text: "needle".into(),
            })
            .collect()
    }

    fn with_lines(n: u32) -> Results {
        let mut results = Results::default();
        results.add(lines(1..n + 1), None);
        results
    }

    fn with_names(mut results: Results) -> Results {
        let named = by_name(&["needle.rs"], "needle", Options::default());
        results.set_names(Names {
            files: named.names,
            ..Names::default()
        });
        results
    }

    #[test]
    fn matches_are_shown_and_picked_while_the_search_goes_on() {
        let t = crate::theme::preset("dark");
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        assert!(so_far(&mut state, g, with_lines(2)));
        assert!(state.is_searching());
        let _ = state.move_by::<()>(Key::Down, &t);
        assert_eq!(state.selected_target().unwrap().line, Some(2));

        // More of the same file goes below: one group, nothing moves.
        let mut more = with_lines(2);
        more.add(lines(3..5), None);
        assert_eq!((more.files.len(), more.files[0].count), (1, 4));
        assert!(!so_far(&mut state, g, more), "no scrolling");
        assert_eq!(state.selected_target().unwrap().line, Some(2));
        assert_eq!(state.results().match_count(), 4);

        assert!(!found(&mut state, g, Ok(Arc::new(with_lines(5)))));
        assert!(!state.is_searching());
        assert_eq!(state.selected_target().unwrap().line, Some(2));
    }

    #[test]
    fn late_file_names_go_first_unless_the_user_already_moved() {
        let t = crate::theme::preset("dark");
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        so_far(&mut state, g, with_lines(3));
        assert!(so_far(&mut state, g, with_names(with_lines(3))));
        assert_eq!(state.rows_selected(), Some(Line::Name(0)));

        let g = searched(&mut state, "needle");
        so_far(&mut state, g, with_lines(3));
        let _ = state.move_by::<()>(Key::Down, &t);
        assert!(so_far(&mut state, g, with_names(with_lines(3))));
        assert_eq!(state.selected_target().unwrap().line, Some(2));
        let above = 2.0 * row_height(&t);
        assert!((state.scroll.offset - above).abs() < 0.01, "as it was");
    }

    #[test]
    fn a_repeated_search_waits_for_the_row_it_comes_back_to() {
        let mut state = State::default();
        let g = searched(&mut state, "needle");
        found(&mut state, g, Ok(Arc::new(with_lines(300))));
        state.update(Message::Activate(150));
        let g = state.refresh().unwrap().generation;
        assert!(!so_far(&mut state, g, with_lines(300)), "names may come");
        let mut few = with_lines(160);
        few.set_names(Names::default());
        assert!(!so_far(&mut state, g, few));
        assert!(state.selected_target().is_none(), "still the old rows");
        let mut enough = with_lines(280);
        enough.set_names(Names::default());
        assert!(so_far(&mut state, g, enough));
        assert_eq!(state.selected, Some(150));
    }

    #[test]
    fn typing_keeps_the_list_of_files_until_they_change() {
        let mut state = State::default();
        let request = |state: &mut State| {
            state.query.push('n');
            state.restart().unwrap()
        };
        let first = request(&mut state).files;
        assert!(Arc::ptr_eq(&first, &request(&mut state).files));
        state.mask = "*.rs".into();
        let masked = request(&mut state).files;
        assert!(!Arc::ptr_eq(&first, &masked));
        state.files_changed();
        assert!(!Arc::ptr_eq(&masked, &request(&mut state).files));

        // The Files tab's list is of every file: not for a mask.
        state.files_changed();
        state.know_files(Arc::default());
        assert!(!request(&mut state).files.initialized());
        state.mask.clear();
        state.files_changed();
        state.know_files(Arc::default());
        assert!(request(&mut state).files.initialized());
    }
}
