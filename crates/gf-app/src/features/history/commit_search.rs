//! State and result presentation for commit searches within the current graph.

use crate::theme::space as scale;
use std::ops::Range;

use gf_core::model::{Commit, Oid};
use gf_git::{COMMIT_SEARCH_LIMIT, LogOrder, LogQuery};
use iced::widget::{container, responsive, row, space};
use iced::{Element, Length};

use super::{State as History, revision_label, search};
use crate::theme::Tokens;
use crate::widgets::{self, found};

/// The graph range and the snapshot version of its refs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub revision: Option<String>,
    pub all_branches: bool,
    /// A branch's work: only its own line, as the list walks it.
    pub own_line: bool,
    pub refs_key: Option<u64>,
}

impl Scope {
    pub fn query(&self) -> LogQuery {
        LogQuery {
            revisions: self.revision.clone().into_iter().collect(),
            all_refs: self.all_branches && self.revision.is_none(),
            first_parent: self.own_line,
            no_merges: self.own_line,
            order: LogOrder::Topo,
            ..LogQuery::default()
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub generation: u64,
    pub cancel: Option<gf_git::CancellationToken>,
    pub hits: Vec<Hit>,
    pub error: Option<String>,
    pub truncated: bool,
    hash_columns: usize,
    pub locating: bool,
}

impl State {
    pub fn invalidate(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.generation = self.generation.wrapping_add(1);
        self.error = None;
        self.locating = false;
    }

    pub fn set_hits(&mut self, hits: Vec<Hit>) {
        self.hash_columns = hits
            .iter()
            .map(|hit| hit.hash.text.len())
            .max()
            .unwrap_or(7);
        self.hits = hits;
    }

    /// Which hits show the body line that matched.
    pub fn excerpts(&self) -> Vec<bool> {
        self.hits.iter().map(|hit| hit.excerpt.is_some()).collect()
    }

    pub fn clear(&mut self) {
        self.invalidate();
        self.set_hits(Vec::new());
        self.truncated = false;
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.invalidate();
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub id: Oid,
    hash: Line,
    title: Line,
    excerpt: Option<Line>,
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    /// Byte ranges of the matches in `text`.
    marks: Vec<Range<usize>>,
}

impl Line {
    fn view<'a>(
        &self,
        t: &Tokens,
        columns: usize,
        color: iced::Color,
        ready: bool,
    ) -> iced::widget::Row<'a, search::Message> {
        let (color, accent) = if ready {
            (color, t.accent())
        } else {
            (t.dim, t.dim)
        };
        let text = widgets::format::truncate_columns(&self.text, columns);
        if text == self.text {
            return found::marked(t, &text, &self.marks, color, accent);
        }
        let end = text.len() - '…'.len_utf8();
        let marks: Vec<_> = self
            .marks
            .iter()
            .filter(|m| m.start < end)
            .map(|m| m.start..m.end.min(end))
            .collect();
        found::marked(t, &text, &marks, color, accent)
    }
}

/// Every match of `needle` (lowercase), as byte ranges of the original line:
/// lowercasing can change how many bytes a character takes.
fn matches(line: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut lower = String::with_capacity(line.len());
    // Where each character ends in `lower`, and its bytes in `line`.
    let mut chars = Vec::new();
    for (i, ch) in line.char_indices() {
        lower.extend(ch.to_lowercase());
        chars.push((lower.len(), i..i + ch.len_utf8()));
    }
    // The character that byte `at` of `lower` belongs to.
    let of = |at: usize| {
        chars[chars.partition_point(|(end, _)| *end <= at)]
            .1
            .clone()
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    for (at, _) in lower.match_indices(needle) {
        let found = of(at).start..of(at + needle.len() - 1).end;
        // Two matches can share a character that lowercases to several.
        if out.last().is_none_or(|last| last.end <= found.start) {
            out.push(found);
        }
    }
    out
}

/// Trim around the first match while keeping UTF-8 boundaries intact.
fn preview(text: &str, marks: &[Range<usize>], width: usize) -> Line {
    let start = marks.first().map_or(0, |range| {
        text[..range.start]
            .char_indices()
            .rev()
            .nth(width / 4)
            .map_or(0, |(i, ch)| i + ch.len_utf8())
    });
    let end = text[start..]
        .char_indices()
        .nth(width)
        .map_or(text.len(), |(i, _)| start + i);
    let prefix = if start == 0 { "" } else { "…" };
    let suffix = if end == text.len() { "" } else { "…" };
    Line {
        text: format!("{prefix}{}{suffix}", &text[start..end]),
        marks: marks
            .iter()
            .filter(|m| m.start < end)
            .map(|m| m.start - start + prefix.len()..m.end.min(end) - start + prefix.len())
            .collect(),
    }
}

pub fn prepare(commits: Vec<Commit>, term: &str) -> Vec<Hit> {
    let needle: String = term.trim().chars().flat_map(char::to_lowercase).collect();
    let hash_query = needle.len() >= 4 && needle.bytes().all(|b| b.is_ascii_hexdigit());
    commits
        .iter()
        .take(COMMIT_SEARCH_LIMIT + 1)
        .map(|commit| {
            let id = commit.id.as_str();
            let hash_match = hash_query && id.starts_with(&needle);
            let mut hash_len = 7;
            while commits.iter().any(|other| {
                other.id != commit.id && other.id.as_str().starts_with(&id[..hash_len])
            }) {
                hash_len += 1;
            }
            let title_marks = matches(&commit.summary, &needle);
            let excerpt = title_marks
                .is_empty()
                .then(|| {
                    commit.body.lines().find_map(|line| {
                        let marks = matches(line, &needle);
                        (!marks.is_empty()).then(|| preview(line, &marks, 100))
                    })
                })
                .flatten();
            Hit {
                id: commit.id.clone(),
                hash: Line {
                    text: id[..hash_len].to_owned(),
                    marks: hash_match
                        .then_some(0..needle.len().min(hash_len))
                        .into_iter()
                        .collect(),
                },
                title: preview(&commit.summary, &title_marks, 120),
                excerpt,
            }
        })
        .collect()
}

impl State {
    /// A found commit, or the body line under it.
    fn row_view<'a>(
        &'a self,
        t: &'a Tokens,
        index: usize,
        excerpt: bool,
        ready: bool,
    ) -> Element<'a, search::Message> {
        let Some(hit) = self.hits.get(index) else {
            return space().into();
        };
        let hash_width = Length::Fixed(t.cols(self.hash_columns));
        let (hash, line): (Element<'a, search::Message>, _) = if excerpt {
            (
                space().width(hash_width).into(),
                hit.excerpt.as_ref().unwrap_or(&hit.title),
            )
        } else {
            (
                hit.hash
                    .view(t, self.hash_columns, t.hash(), ready)
                    .width(hash_width)
                    .into(),
                &hit.title,
            )
        };
        let color = if excerpt { t.dim } else { t.fg };
        let line = responsive(move |size| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let columns = (size.width / t.cols(1)).floor() as usize;
            container(line.view(t, columns, color, ready))
                .height(Length::Fill)
                .align_y(iced::Alignment::Center)
                .into()
        });
        row![hash, line]
            .spacing(scale::M)
            .align_y(iced::Alignment::Center)
            .clip(true)
            .into()
    }
}

impl History {
    pub(super) fn history_search_view<'a>(
        &'a self,
        t: &'a Tokens,
        all: bool,
        snap: &crate::repo_tab::Snapshot,
    ) -> Element<'a, super::Message> {
        let Some(search) = self.search_state() else {
            return widgets::empty_hint(t, "search is closed");
        };
        let revision = self.revision.as_deref().map(revision_label);
        let range = revision.unwrap_or(if all { "all branches" } else { "HEAD" });
        let commits = &self.commit_search;
        let empty = snap.status.head.oid.is_none()
            && revision.is_none()
            && (!all || (snap.history_all_branches && snap.history.commits.is_empty()));
        search
            .view(
                t,
                search::View {
                    hint: if empty {
                        "No commits yet"
                    } else {
                        "Type part of a commit message, 4 or more hash characters, or a file path to see its history"
                    },
                    commits: search::About {
                        scope: format!("on {range}"),
                        none: if empty {
                            "No commits yet".into()
                        } else {
                            format!("No matching commits on {range}")
                        },
                        error: commits.error.as_deref(),
                        truncated: commits.truncated,
                    },
                    files: search::About {
                        scope: format!("files at {}", revision.unwrap_or("HEAD")),
                        none: self
                            .file_search
                            .status_text()
                            .unwrap_or("No matching files")
                            .into(),
                        error: self.file_search.error(),
                        truncated: false,
                    },
                    locating: commits.locating,
                },
                move |line, ready| match line {
                    search::Row::Commit(i) => commits.row_view(t, i, false, ready),
                    search::Row::Excerpt(i) => commits.row_view(t, i, true, ready),
                    search::Row::File(i) => self.file_search.row_view(t, i, ready),
                    _ => space().into(),
                },
            )
            .map(super::Message::Search)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_the_original_unicode_text_and_retains_it_in_a_preview() {
        let text = format!("{} 한글 İSTANBUL here", "x".repeat(200));
        let needle = "i\u{307}stanbul";
        let line = preview(&text, &matches(&text, needle), 40);
        assert!(line.text.starts_with('…'));
        assert_eq!(&line.text[line.marks[0].clone()], "İSTANBUL");
    }

    #[test]
    fn every_match_of_a_line_is_marked() {
        assert_eq!(matches("Login: fix login", "login"), [0..5, 11..16]);
        assert_eq!(matches("로그인 로그", "로그"), [0..6, 10..16]);
        assert!(matches("anything", "").is_empty());
        // `İ` lowercases to `i` and a dot above it: both are one character.
        assert_eq!(matches("aİb", "i\u{307}b").first(), Some(&(1..4)));
    }
}
