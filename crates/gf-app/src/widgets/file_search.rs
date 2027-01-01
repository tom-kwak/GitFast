//! Search state and match rendering shared by the file and blame views.

use std::ops::Range;
use std::sync::Arc;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, operation, rich_text, row, span, text_input};
use iced::{Element, Font, Length, Pixels, Rectangle, Size, Task, Vector, alignment};
use regex::{Regex, RegexBuilder};

use crate::highlight::Spans;
use crate::theme::{Tokens, style};

use super::{self as widgets, dim, format, withhold::withhold};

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

/// The pattern the query stands for; `None` for an invalid expression.
pub fn pattern(query: &str, options: Options) -> Option<Regex> {
    let body = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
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

/// What `found` becomes in place of a match of `pattern`: in a regular
/// expression `$1`, `$&`, `\n`, `\t` and `\\` stand for what they do in
/// other editors; else the text is put in as it is.
pub fn expanded(
    pattern: &Regex,
    options: Options,
    replacement: &str,
    line: &str,
    at: usize,
) -> Option<(Range<usize>, String)> {
    let found = pattern.captures_at(line, at)?;
    let range = found.get(0)?.range();
    let text = if options.regex {
        let mut text = String::new();
        found.expand(&template(pattern, replacement), &mut text);
        text
    } else {
        replacement.to_owned()
    };
    Some((range, text))
}

/// [`Regex`] takes `$1a` for the group "1a": numbers are braced. And it puts
/// nothing for a group there is not: any other `$` is meant as it is written,
/// as in `${PORT}`.
fn template(pattern: &Regex, replacement: &str) -> String {
    let named = |name: &str| pattern.capture_names().flatten().any(|n| n == name);
    let mut out = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => out.extend(['\\', other]),
                None => out.push('\\'),
            },
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                out.push_str("$$");
            }
            '$' if chars.peek() == Some(&'&') => {
                chars.next();
                out.push_str("${0}");
            }
            '$' if chars.peek().is_some_and(char::is_ascii_digit) => {
                out.push_str("${");
                while let Some(digit) = chars.peek().filter(|c| c.is_ascii_digit()) {
                    out.push(*digit);
                    chars.next();
                }
                out.push('}');
            }
            '$' => {
                let rest: String = chars.clone().collect();
                let braced = rest.strip_prefix('{').and_then(|rest| {
                    let (name, _) = rest.split_once('}')?;
                    let number = !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
                    (number || named(name)).then_some(())
                });
                let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_');
                let name = &rest[..end.unwrap_or(rest.len())];
                if braced.is_some() {
                    out.push('$');
                } else if named(name) {
                    out.push_str(&format!("${{{name}}}"));
                    for _ in name.chars() {
                        chars.next();
                    }
                } else {
                    out.push_str("$$");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The second row of the bar: what takes the place of the matches.
pub struct Replace<'a, M> {
    pub field: &'static str,
    pub on_input: Box<dyn Fn(String) -> M + 'a>,
    /// The row is shown (else only the button that shows it).
    pub shown: bool,
    pub toggle: M,
    pub one: M,
    pub all: M,
}

#[derive(Debug, Clone)]
pub struct Search<P> {
    open: bool,
    query: String,
    options: Options,
    replacement: String,
    replacing: bool,
    generation: u64,
    pending: bool,
    hits: Arc<[Hit<P>]>,
    active: usize,
    /// The active match and how many there are, as last known: it stays on
    /// screen while the next search runs, so typing does not make it blink.
    count: Option<(usize, usize)>,
}

/// A match in display order, with a byte range in the original line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit<P> {
    pub row: u32,
    pub pane: P,
    start: u32,
    end: u32,
}

impl<P> Hit<P> {
    /// A place in row `row` that is no search match (a line to reveal).
    pub fn at(row: u32, pane: P, range: Range<u32>) -> Self {
        Self {
            row,
            pane,
            start: range.start,
            end: range.end,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

impl<P> Default for Search<P> {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            options: Options::default(),
            replacement: String::new(),
            replacing: false,
            generation: 0,
            pending: false,
            hits: Arc::default(),
            active: 0,
            count: None,
        }
    }
}

impl<P: PartialEq> Search<P> {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) -> bool {
        !std::mem::replace(&mut self.open, true)
    }

    pub fn close(&mut self) {
        self.open = false;
        self.count = None;
        self.clear_results();
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn flip(&mut self, toggle: Toggle) {
        self.options.flip(toggle);
    }

    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    pub fn set_replacement(&mut self, replacement: String) {
        self.replacement = replacement;
    }

    pub fn replacing(&self) -> bool {
        self.replacing
    }

    pub fn set_replacing(&mut self, replacing: bool) {
        self.replacing = replacing;
    }

    pub fn restart(&mut self) -> Option<(u64, String)> {
        self.clear_results();
        if !self.open || self.query.is_empty() {
            self.count = None;
            return None;
        }
        self.pending = true;
        Some((self.generation, self.query.clone()))
    }

    pub fn accept(&mut self, generation: u64, hits: Arc<[Hit<P>]>) -> bool {
        if self.generation != generation || !self.pending {
            return false;
        }
        self.pending = false;
        self.hits = hits;
        self.count = Some((0, self.hits.len()));
        !self.hits.is_empty()
    }

    pub fn move_match(&mut self, back: bool) -> bool {
        let len = self.hits.len();
        if len == 0 {
            return false;
        }
        self.active = if back {
            self.active.checked_sub(1).unwrap_or(len - 1)
        } else {
            (self.active + 1) % len
        };
        self.count = Some((self.active, len));
        true
    }

    /// Makes the first match at or after byte `byte` of row `row` the
    /// active one (the last match when none comes after it).
    pub fn select_near(&mut self, row: u32, byte: usize) {
        if self.hits.is_empty() {
            return;
        }
        let after = self
            .hits
            .partition_point(|hit| (hit.row, hit.start as usize) < (row, byte));
        self.active = after.min(self.hits.len() - 1);
        self.count = Some((self.active, self.hits.len()));
    }

    /// As [`Self::select_near`], but past the last match it starts over, as
    /// replacing one match after another does.
    pub fn select_after(&mut self, row: u32, byte: usize) {
        self.select_near(row, byte);
        let past = self
            .active_match()
            .is_some_and(|hit| (hit.row, hit.start as usize) < (row, byte));
        if past {
            self.active = 0;
            self.count = Some((0, self.hits.len()));
        }
    }

    pub fn has_matches(&self) -> bool {
        !self.hits.is_empty()
    }

    pub fn active_match(&self) -> Option<&Hit<P>> {
        self.hits.get(self.active)
    }

    pub fn row_hits(&self, row: usize, pane: P) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let start = self.hits.partition_point(|hit| (hit.row as usize) < row);
        self.hits[start..]
            .iter()
            .take_while(move |hit| hit.row as usize == row)
            .enumerate()
            .filter(move |(_, hit)| hit.pane == pane)
            .map(move |(i, hit)| (hit.range(), start + i == self.active))
    }

    fn clear_results(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = false;
        self.hits = Arc::default();
        self.active = 0;
    }

    fn count_text(&self) -> String {
        match self.count {
            Some((_, 0)) => "0 of 0".into(),
            Some((active, len)) => format!("{} of {len}", active + 1),
            None if self.pending => "Searching…".into(),
            None => String::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        t: &'a Tokens,
        field: &'static str,
        query: impl Fn(String) -> M + 'a,
        move_match: impl Fn(bool) -> M,
        flip: impl Fn(Toggle) -> M,
        replace: Option<Replace<'a, M>>,
        close: M,
    ) -> Element<'a, M> {
        // As wide for any count, or the field would change size at each key.
        let invalid = self.options.regex
            && !self.query.is_empty()
            && pattern(&self.query, self.options).is_none();
        let count = if invalid {
            "bad regex".into()
        } else {
            self.count_text()
        };
        let count = container(dim(t, count).wrapping(Wrapping::None)).width(t.cols(14));
        let can_move = self.count.is_some_and(|(_, len)| len > 1);
        // As tall on both rows, so their columns line up.
        #[allow(clippy::cast_possible_truncation)]
        let height = (t.font_size * 1.3 + t.pad(4.0, 4.0).top * 2.0).ceil();
        let input = |hint: &'static str,
                     value: &'a str,
                     id: &'static str,
                     on: Box<dyn Fn(String) -> M + 'a>| {
            container(withhold(
                text_input(hint, value)
                    .id(id)
                    .on_input(on)
                    .font(widgets::text_font(t))
                    .size(t.font_size)
                    .padding(t.pad(4.0, 4.0))
                    .width(Length::Fill)
                    .style(style::field_input(t)),
            ))
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .align_y(iced::Alignment::Center)
        };
        let option = |label: &str, on: bool, which: Toggle, what: &str, key: &str| {
            let state = if on { "on" } else { "off" };
            widgets::tip(
                t,
                widgets::text_button_with_color(
                    t,
                    label,
                    None,
                    if on { t.accent() } else { t.dim },
                    Some(flip(which)),
                ),
                format!("{what}: {state}  {key}"),
            )
        };
        let o = self.options;
        let cell = |content: Element<'a, M>| {
            container(content)
                .height(Length::Fixed(height))
                .align_y(iced::Alignment::Center)
        };
        let find = row![
            option("Aa", o.case_sensitive, Toggle::Case, "match case", "⌥⌘C"),
            option("ab", o.whole_word, Toggle::Word, "whole words", "⌥⌘W"),
            option(".*", o.regex, Toggle::Regex, "regular expression", "⌥⌘R"),
            count,
            widgets::icon_button_maybe(
                t,
                "↑",
                t.accent(),
                "Previous match · ⇧Enter / ⌘⇧G",
                can_move.then(|| move_match(true)),
            ),
            widgets::icon_button_maybe(
                t,
                "↓",
                t.accent(),
                "Next match · Enter / ⌘G",
                can_move.then(|| move_match(false)),
            ),
            widgets::icon_button(t, "✕", t.dim, "Close search · Esc", close),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let query = input("Find in file…", &self.query, field, Box::new(query));
        let Some(replace) = replace else {
            return row![query, cell(find.into())]
                .spacing(6)
                .align_y(iced::Alignment::Center)
                .into();
        };
        let chevron = t.cols(3);
        let shown = replace.shown;
        let switch = widgets::icon_button(
            t,
            if shown { "▾" } else { "▸" },
            t.dim,
            if shown {
                "hide replace"
            } else {
                "replace · ⌥⌘F"
            },
            replace.toggle,
        );
        // Columns, not rows: the buttons take what they need and both
        // fields get the rest.
        let mut fields = column![query].spacing(4);
        let mut actions = column![cell(find.into())].spacing(4);
        if shown {
            let can_replace = self.has_matches();
            let buttons = row![
                widgets::icon_button_maybe(
                    t,
                    "⇄",
                    t.accent(),
                    "replace · Enter",
                    can_replace.then_some(replace.one),
                ),
                widgets::icon_button_maybe(
                    t,
                    "⇉",
                    t.accent(),
                    "replace all · ⌘Enter",
                    can_replace.then_some(replace.all),
                ),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center);
            fields = fields.push(input(
                "Replace…",
                &self.replacement,
                replace.field,
                replace.on_input,
            ));
            actions = actions.push(cell(buttons.into()));
        }
        row![
            cell(switch).width(chevron),
            fields.width(Length::Fill),
            actions,
        ]
        .spacing(6)
        .into()
    }
}

/// Search displayed lines in order, preserving byte offsets in the source text.
pub fn matches<'a, P: Copy>(
    query: &str,
    options: Options,
    rows: impl IntoIterator<Item = (usize, P, &'a str)>,
) -> Arc<[Hit<P>]> {
    let Some(pattern) = pattern(query, options) else {
        return Arc::default();
    };
    let mut hits = Vec::new();
    for (row, pane, text) in rows {
        let Ok(row) = u32::try_from(row) else { break };
        hits.extend(
            pattern
                .find_iter(text)
                .filter(|m| !m.is_empty())
                .map_while(|m| {
                    Some(Hit {
                        row,
                        pane,
                        start: u32::try_from(m.start()).ok()?,
                        end: u32::try_from(m.end()).ok()?,
                    })
                }),
        );
    }
    hits.into()
}

pub fn focus<M: Send + 'static>(field: &'static str) -> Task<M> {
    operation::focus(field).chain(operation::select_all(field))
}

/// Width in columns with the same four spaces used to display a tab.
pub fn line_width(line: &str) -> usize {
    widgets::virtual_list::columns(line) + 3 * line.bytes().filter(|&byte| byte == b'\t').count()
}

pub fn reveal_match<M: Send + 'static, P>(
    hit: &Hit<P>,
    raw: &str,
    t: &Tokens,
    list: &'static str,
    code_x: f32,
    row_height: f32,
) -> Task<M> {
    #[allow(clippy::cast_precision_loss)] // The row index becomes a pixel coordinate.
    let y = hit.row as f32 * row_height;
    let range = hit.range();
    let x = match_bounds(t, raw, range.clone()).unwrap_or_else(|| {
        let x = |byte| t.cols(line_width(&raw[..byte]));
        x(range.start)..x(range.end)
    });
    iced::advanced::widget::operate(Reveal {
        target: Id::from(list),
        x: Some(x),
        pinned: code_x,
        y: y..y + row_height,
        center: true,
    })
}

// Use the same rich-text shaping as the rendered matches. A fractional
// error per column can otherwise scroll a distant match off the screen.
fn match_bounds(t: &Tokens, raw: &str, range: Range<usize>) -> Option<Range<f32>> {
    let spans = [
        span::<(), Font>(format::code_text(&raw[..range.start])),
        span(if range.end == raw.len() {
            format::code_line(&raw[range.clone()])
        } else {
            format::code_text(&raw[range.clone()])
        }),
        span(format::code_line(&raw[range.end..])),
    ];
    let paragraph = Paragraph::with_spans(text::Text {
        content: &spans,
        bounds: Size::INFINITE,
        size: Pixels(t.font_size),
        line_height: text::LineHeight::default(),
        font: crate::platform::mono_font(),
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: Wrapping::None,
    });
    let mut bounds = paragraph.span_bounds(1).into_iter();
    let first = bounds.next()?;
    Some(
        bounds.fold(first.x..first.x + first.width, |range, bounds| {
            range.start.min(bounds.x)..range.end.max(bounds.x + bounds.width)
        }),
    )
}

/// Draw code with syntax colors, an optional change block and search matches.
/// Search matches take precedence where both backgrounds overlap.
pub fn code_text<'a, M: 'a>(
    t: &'a Tokens,
    raw: &'a str,
    syntax: Option<&'a Spans>,
    change: Option<(Range<usize>, iced::Color)>,
    hits: impl Iterator<Item = (std::ops::Range<usize>, bool)>,
) -> Element<'a, M> {
    let mut hits = hits.peekable();
    if hits.peek().is_none() && change.is_none() {
        return match syntax {
            Some(spans) => widgets::highlighted_line(t, spans, raw),
            None => widgets::code(t, format::code_line(raw))
                .shaping(text::Shaping::Advanced)
                .wrapping(Wrapping::None)
                .into(),
        };
    }
    let colors = syntax
        .into_iter()
        .flat_map(Spans::lengths)
        .map(|(tone, len)| (len, t.tone(tone)))
        .chain(std::iter::once((raw.len(), t.fg)));
    let mut spans = Vec::new();
    let mut at = 0;
    for (length, color) in colors {
        let end = (at + length).min(raw.len());
        while at < end {
            let (next, is_match) = match hits.peek() {
                Some((range, active)) if range.start <= at => (range.end.min(end), Some(*active)),
                Some((range, _)) => (range.start.min(end), None),
                None => (end, None),
            };
            let (next, change_color) = match &change {
                Some((range, _)) if at < range.start => (next.min(range.start), None),
                Some((range, color)) if at < range.end => (next.min(range.end), Some(*color)),
                _ => (next, None),
            };
            let text = if next == raw.len() {
                format::code_line(&raw[at..next])
            } else {
                format::code_text(&raw[at..next])
            };
            let piece = span::<(), iced::Font>(text).color(color);
            spans.push(if let Some(active) = is_match {
                let (background, foreground) = t.find_match(active);
                piece.background(background).color(foreground)
            } else if let Some(background) = change_color {
                piece.background(background)
            } else {
                piece
            });
            at = next;
            if hits.peek().is_some_and(|(range, _)| range.end == at) {
                hits.next();
            }
        }
        if at == raw.len() {
            break;
        }
    }
    rich_text(spans)
        .font(crate::platform::mono_font())
        .size(t.font_size)
        .wrapping(Wrapping::None)
        .into()
}

/// The viewport can shrink when a selection opens a details panel.
/// Measure it after layout and leave the horizontal scroll untouched.
pub fn reveal_row<M: Send + 'static>(list: &'static str, index: usize, height: f32) -> Task<M> {
    #[allow(clippy::cast_precision_loss)]
    let y = index as f32 * height;
    iced::advanced::widget::operate(Reveal {
        target: Id::from(list),
        x: None,
        pinned: 0.0,
        y: y..y + height,
        center: true,
    })
}

/// Scrolls `list` just enough to show `x` on row `index`, as an editor
/// follows its cursor.
pub fn reveal_place<M: Send + 'static>(
    list: &'static str,
    x: Range<f32>,
    index: usize,
    height: f32,
) -> Task<M> {
    #[allow(clippy::cast_precision_loss)]
    let y = index as f32 * height;
    iced::advanced::widget::operate(Reveal {
        target: Id::from(list),
        x: Some(x),
        pinned: 0.0,
        y: y..y + height,
        center: false,
    })
}

struct Reveal {
    target: Id,
    /// Put a row that was out of view in the middle, not at the edge.
    center: bool,
    /// The match, from the start of the code.
    x: Option<Range<f32>>,
    /// Width of the columns before the code, which stay in place when the
    /// list has room (see [`crate::widgets::pin`]) and so hide what
    /// scrolls under them.
    pinned: f32,
    y: Range<f32>,
}

impl<M> Operation<M> for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<M>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&self.target) {
            return;
        }
        let margin = crate::widgets::virtual_list::SCROLLBAR;
        let width = bounds.width
            - if content.height > bounds.height {
                margin
            } else {
                0.0
            };
        let height = bounds.height
            - if content.width > bounds.width {
                margin
            } else {
                0.0
            };
        // The code shows in what pinned columns leave of the width; columns
        // too wide to pin scroll with it (as the pin decides, by the whole
        // viewport).
        let pinned = crate::widgets::pin::pinned_width(self.pinned, bounds.width);
        let lead = self.pinned - pinned;
        let x = self.x.as_ref().and_then(|x| {
            reveal_axis(
                &(x.start + lead..x.end + lead),
                translation.x,
                width - pinned,
            )
        });
        let y = reveal_axis(&self.y, translation.y, height).map(|edge| {
            if self.center {
                ((self.y.start + self.y.end - height) / 2.0).max(0.0)
            } else {
                edge
            }
        });
        if x.is_some() || y.is_some() {
            state.scroll_to(AbsoluteOffset { x, y });
        }
    }
}

fn reveal_axis(hit: &Range<f32>, offset: f32, size: f32) -> Option<f32> {
    if hit.start < offset {
        Some(hit.start)
    } else if hit.end > offset + size {
        Some((hit.end - size).min(hit.start))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dollar_that_names_no_group_stays_in_the_replacement() {
        let options = Options {
            regex: true,
            ..Options::default()
        };
        let pattern = pattern(r"(?P<key>\w+)=(\d+)", options).expect("a pattern");
        let put = |replacement| {
            let found = expanded(&pattern, options, replacement, "port=80", 0);
            found.expect("a match").1
        };
        assert_eq!(put("port=${PORT} $HOME $"), "port=${PORT} $HOME $");
        assert_eq!(
            put("$key:${key}:$2:${2}:$$:$&"),
            "port:port:80:80:$:port=80"
        );
    }

    #[test]
    fn the_count_stays_while_the_next_search_runs() {
        let mut search = Search::<()>::default();
        search.open();
        search.set_query("a".into());
        let (generation, _) = search.restart().expect("a search");
        assert_eq!(search.count_text(), "Searching…");
        search.accept(
            generation,
            matches("a", Options::default(), [(0, (), "a a a")]),
        );
        search.move_match(false);
        assert_eq!(search.count_text(), "2 of 3");
        search.set_query("ab".into());
        let (generation, _) = search.restart().expect("a search");
        assert_eq!(search.count_text(), "2 of 3");
        search.accept(
            generation,
            matches("ab", Options::default(), [(0, (), "a a a")]),
        );
        assert_eq!(search.count_text(), "0 of 0");
        search.set_query(String::new());
        assert!(search.restart().is_none());
        assert_eq!(search.count_text(), "");
    }

    #[test]
    fn reveals_offscreen_matches_without_moving_visible_matches() {
        assert_eq!(reveal_axis(&(130.0..140.0), 100.0, 50.0), None);
        assert_eq!(reveal_axis(&(80.0..85.0), 100.0, 50.0), Some(80.0));
        assert_eq!(reveal_axis(&(160.0..170.0), 100.0, 50.0), Some(120.0));
        assert_eq!(reveal_axis(&(110.0..200.0), 100.0, 50.0), Some(110.0));
    }
}
