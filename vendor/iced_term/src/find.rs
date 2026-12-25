//! gf patch: finding text in a terminal's screen and scrollback.
//!
//! Text is matched a logical line at a time: rows the terminal wrapped are
//! joined, so a match may continue on the next row. The current match is
//! the terminal's selection, as in xterm.js (VS Code): it moves with the
//! text while output scrolls, it can be copied, and it stays when the
//! search is closed.

use crate::graphics::PLACEHOLDER;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{search::Match, Term};
use alacritty_terminal::Grid;
use regex::Regex;

/// Rows at the top of the screen that gf's find bar lies over: a match
/// there counts as out of sight.
const COVERED: i32 = 3;

/// How far outside the screen a wrapped line is followed for its matches on
/// screen (they are looked for on every draw).
const WRAP_LIMIT: i32 = 100;

/// Columns between tab stops (a program may set others; few do).
const TAB: usize = 8;

/// Which match becomes the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    /// None: only count again.
    Stay,
    /// The current place if it (still) matches, else the match before it;
    /// the newest one without a current place. For a query being typed.
    Here,
    /// The match before (above) the current one, wrapping around.
    Older,
    /// The match after (below) the current one, wrapping around.
    Newer,
}

/// What a search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Found {
    pub total: usize,
    /// The current match, counted from the oldest (0 is the first).
    pub current: Option<usize>,
}

/// Looks through the whole grid and makes the match `seek` asks for the
/// selection, scrolling to it.
pub(crate) fn find<T: EventListener>(term: &mut Term<T>, regex: &Regex, seek: Seek) -> Found {
    let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
    let at = selected.map(|range| range.start);
    let mut total = 0;
    let (mut first, mut last, mut before, mut after, mut same) = (None, None, None, None, None);
    let rows = term.topmost_line()..=term.bottommost_line();
    each_match(term.grid(), *rows.start(), *rows.end(), regex, |found| {
        let hit = Some((total, found.clone()));
        if let Some(range) = selected {
            if (range.start, range.end) == (*found.start(), *found.end()) {
                same = Some(total);
            }
        }
        let start = *found.start();
        if at.is_some_and(|at| start < at || (seek == Seek::Here && start == at)) {
            before.clone_from(&hit);
        }
        if after.is_none() && at.is_some_and(|at| start > at) {
            after.clone_from(&hit);
        }
        if first.is_none() {
            first.clone_from(&hit);
        }
        last = hit;
        total += 1;
    });
    let target = match seek {
        Seek::Stay => return Found { total, current: same },
        Seek::Here | Seek::Older => before.or(last),
        Seek::Newer => after.or(first),
    };
    match &target {
        Some((_, found)) => {
            let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
            selection.update(*found.end(), Side::Right);
            term.selection = Some(selection);
            reveal(term, found.start().line);
        },
        // What was typed is nowhere: the next try starts at the newest line.
        None => term.selection = None,
    }
    Found {
        total,
        current: target.map(|(index, _)| index),
    }
}

/// Scrolls `line` to the middle of the screen unless it is in sight.
fn reveal<T: EventListener>(term: &mut Term<T>, line: Line) {
    let screen = term.screen_lines() as i32;
    let offset = term.grid().display_offset() as i32;
    if (COVERED.min(screen / 3)..screen).contains(&(line.0 + offset)) {
        return;
    }
    let target = (screen / 2 - line.0).clamp(0, term.history_size() as i32);
    term.scroll_display(Scroll::Delta(target - offset));
}

/// The matches on screen, oldest first.
pub(crate) fn visible<T>(term: &Term<T>, regex: &Regex) -> Vec<Match> {
    let grid = term.grid();
    let top = Line(-(grid.display_offset() as i32));
    let bottom = top + term.bottommost_line().0;
    let mut start = top;
    let highest = (top - WRAP_LIMIT).max(term.topmost_line());
    while start > highest && wraps(grid, start - 1) {
        start -= 1;
    }
    let mut end = bottom;
    let lowest = (bottom + WRAP_LIMIT).min(term.bottommost_line());
    while end < lowest && wraps(grid, end) {
        end += 1;
    }
    let mut matches = Vec::new();
    each_match(grid, start, end, regex, |found| {
        if found.end().line >= top && found.start().line <= bottom {
            matches.push(found);
        }
    });
    matches
}

/// Whether the text of row `line` goes on in the next one.
fn wraps(grid: &Grid<Cell>, line: Line) -> bool {
    grid[line][grid.last_column()].flags.contains(Flags::WRAPLINE)
}

/// Calls `on` with each match in the rows `first..=last`, in order.
fn each_match(
    grid: &Grid<Cell>,
    first: Line,
    last: Line,
    regex: &Regex,
    mut on: impl FnMut(Match),
) {
    let mut text = String::new();
    // Where each character of `text` is: its first byte and its cell.
    let mut cells: Vec<(usize, Point)> = Vec::new();
    let mut start = first;
    while start <= last {
        let mut end = start;
        while end < last && wraps(grid, end) {
            end += 1;
        }
        text.clear();
        each_char(grid, start, end, |cell, _| push(&mut text, cell));
        // Cells nothing was printed in look like spaces.
        let len = text.trim_end_matches([' ', '\t']).len();
        cells.clear();
        for found in regex.find_iter(&text[..len]).filter(|m| !m.is_empty()) {
            // Most lines hold no match: their cells are not looked up.
            if cells.is_empty() {
                let mut at = 0;
                let mut buffer = String::new();
                each_char(grid, start, end, |cell, point| {
                    cells.push((at, point));
                    buffer.clear();
                    push(&mut buffer, cell);
                    at += buffer.len();
                });
            }
            let cell_at = |byte| cells[cells.partition_point(|(at, _)| *at <= byte) - 1].1;
            let from = cell_at(found.start());
            let mut to = cell_at(found.end() - 1);
            if grid[to].flags.contains(Flags::WIDE_CHAR) {
                to.column += 1;
            }
            on(from..=to);
        }
        start = end + 1;
    }
}

/// The selected text if it is on one line (rows the terminal wrapped are
/// one), as [`find`] reads it: looked for, it is found.
pub(crate) fn selected_line<T: EventListener>(term: &Term<T>) -> Option<String> {
    let range = term.selection.as_ref()?.to_range(term)?;
    let (first, last) = (range.start.line, range.end.line);
    let grid = term.grid();
    let one_line = (first.0..last.0).all(|line| wraps(grid, Line(line)));
    if !one_line || (range.is_block && first != last) {
        return None;
    }
    let mut text = String::new();
    each_char(grid, first, last, |cell, point| {
        let selected = (range.start..=range.end).contains(&point);
        if selected && cell.c != PLACEHOLDER {
            push(&mut text, cell);
        }
    });
    text.truncate(text.trim_end().len());
    (!text.is_empty()).then_some(text)
}

/// The cells of the rows `first..=last` that hold a character, not the
/// second half of a wide one. A tab is one character, as in what is copied:
/// the blank cells up to its stop are left out.
fn each_char(grid: &Grid<Cell>, first: Line, last: Line, mut on: impl FnMut(&Cell, Point)) {
    let mut line = first;
    while line <= last {
        let row = &grid[line];
        let mut in_tab = false;
        for column in 0..grid.columns() {
            let cell = &row[Column(column)];
            in_tab = in_tab && column % TAB != 0 && cell.c == ' ';
            if in_tab {
                continue;
            }
            in_tab = cell.c == '\t';
            if !cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                on(cell, Point::new(line, Column(column)));
            }
        }
        line += 1;
    }
}

fn push(text: &mut String, cell: &Cell) {
    text.push(cell.c);
    text.extend(cell.zerowidth().unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{test::TermSize, Config};
    use alacritty_terminal::vte::ansi::Processor;

    fn term(columns: usize, lines: usize, history: usize, output: &str) -> Term<VoidListener> {
        let config = Config {
            scrolling_history: history,
            ..Config::default()
        };
        let mut term = Term::new(config, &TermSize::new(columns, lines), VoidListener);
        print(&mut term, output);
        term
    }

    fn print(term: &mut Term<VoidListener>, output: &str) {
        let mut parser: Processor = Processor::new();
        parser.advance(term, output.as_bytes());
    }

    fn re(pattern: &str) -> Regex {
        Regex::new(pattern).expect("valid regex")
    }

    fn at(total: usize, current: usize) -> Found {
        Found {
            total,
            current: Some(current),
        }
    }

    #[test]
    fn it_starts_at_the_newest_match_and_wraps_both_ways() {
        let mut term = term(20, 4, 100, "hit 1\r\nno\r\nhit 2\r\nhit 3\r\n");
        let hit = re("hit");
        assert_eq!(find(&mut term, &hit, Seek::Here), at(3, 2));
        assert_eq!(find(&mut term, &hit, Seek::Older), at(3, 1));
        // A longer query keeps its place while that still matches.
        assert_eq!(find(&mut term, &re("hit 2"), Seek::Here), at(1, 0));
        assert_eq!(term.selection_to_string().as_deref(), Some("hit 2"));
        assert_eq!(find(&mut term, &hit, Seek::Older), at(3, 0));
        assert_eq!(find(&mut term, &hit, Seek::Older), at(3, 2));
        assert_eq!(find(&mut term, &hit, Seek::Newer), at(3, 0));
        // Nothing found: no place is kept.
        assert_eq!(find(&mut term, &re("absent"), Seek::Here), Found::default());
        assert!(term.selection.is_none());
        assert_eq!(find(&mut term, &hit, Seek::Stay), Found { total: 3, current: None });
    }

    #[test]
    fn a_match_in_the_scrollback_is_scrolled_to_and_follows_its_text() {
        let mut term = term(20, 9, 100, "needle\r\n");
        for i in 0..50 {
            print(&mut term, &format!("line {i}\r\n"));
        }
        let needle = re("needle");
        assert!(visible(&term, &needle).is_empty());
        assert_eq!(find(&mut term, &needle, Seek::Here), at(1, 0));
        assert_eq!(visible(&term, &needle).len(), 1);
        // More output moves the text up; it stays the current match.
        print(&mut term, "more\r\nmore\r\n");
        assert_eq!(find(&mut term, &needle, Seek::Stay), at(1, 0));
        assert_eq!(term.selection_to_string().as_deref(), Some("needle"));
        // Back to the newest lines.
        assert_eq!(find(&mut term, &re("line 49"), Seek::Newer), at(1, 0));
        assert_eq!(visible(&term, &re("line 49")).len(), 1);
    }

    #[test]
    fn a_match_goes_on_over_a_wrapped_row_but_not_over_a_line_break() {
        let mut term = term(8, 4, 100, "12345 needle\r\nnee\r\ndle\r\n");
        assert_eq!(find(&mut term, &re("needle"), Seek::Here), at(1, 0));
        assert_eq!(term.selection_to_string().as_deref(), Some("needle"));
        // Also when its first row is above the screen.
        let mut term = self::term(8, 2, 100, "12345 needle\r\n");
        term.scroll_display(Scroll::Bottom);
        let matches = visible(&term, &re("needle"));
        assert_eq!(matches.len(), 1);
        assert!(matches[0].start().line < Line(0));
    }

    #[test]
    fn wide_and_combined_characters_are_matched_whole() {
        let mut term = term(20, 4, 100, "가 한글 e\u{301}x end\r\n");
        assert_eq!(find(&mut term, &re("한글"), Seek::Here), at(1, 0));
        let matches = visible(&term, &re("한글"));
        // `가` and a space take three columns; two wide characters four.
        assert_eq!(matches[0].start().column, Column(3));
        assert_eq!(matches[0].end().column, Column(6));
        // The current match is told from the others by the selection.
        let selected = term.selection.as_ref().and_then(|s| s.to_range(&term));
        let selected = selected.expect("a selection");
        assert_eq!((selected.start, selected.end), (*matches[0].start(), *matches[0].end()));
        assert_eq!(find(&mut term, &re("x end$"), Seek::Here), at(1, 0));
        assert_eq!(term.selection_to_string().as_deref(), Some("x end"));
        // Nothing is no match, whatever the pattern.
        assert_eq!(find(&mut term, &re("z*"), Seek::Here).total, 0);
    }

    #[test]
    fn the_selected_line_is_found_again_tabs_and_wrapped_rows_included() {
        let output = "12K\tsrc/a b\r\nx\tlong line that wraps\r\nother\r\n";
        let mut term = term(16, 9, 100, output);
        let mut select = |ty, from: (i32, usize), to: (i32, usize)| {
            let point = |(line, column)| Point::new(Line(line), Column(column));
            let mut selection = Selection::new(ty, point(from), Side::Left);
            selection.update(point(to), Side::Right);
            term.selection = Some(selection);
            let text = selected_line(&term);
            if let Some(text) = &text {
                let found = find(&mut term, &re(&regex::escape(text)), Seek::Here);
                assert_eq!(found, at(1, 0), "{text:?}");
            }
            text
        };
        let simple = SelectionType::Simple;
        assert_eq!(select(simple, (0, 0), (0, 10)).as_deref(), Some("12K\tsrc"));
        // From within the tab's blank cells.
        assert_eq!(select(simple, (0, 5), (0, 10)).as_deref(), Some("src"));
        // A triple click takes the whole line, over its rows.
        let line = select(SelectionType::Lines, (1, 3), (1, 3));
        assert_eq!(line.as_deref(), Some("x\tlong line that wraps"));
        assert_eq!(select(simple, (0, 0), (1, 3)), None, "two lines");
        assert_eq!(select(simple, (5, 0), (5, 3)), None, "nothing there");
    }

    #[test]
    fn the_selected_line_leaves_out_the_cells_of_an_image() {
        let cells = "\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}";
        let mut term = term(16, 4, 0, &format!("{cells}text"));
        let point = |column| Point::new(Line(0), Column(column));
        let mut selection = Selection::new(SelectionType::Simple, point(0), Side::Left);
        selection.update(point(5), Side::Right);
        term.selection = Some(selection);
        assert_eq!(selected_line(&term).as_deref(), Some("text"));
    }

    /// `cargo test --release -p iced_term -- --ignored --nocapture memory_of_the_scrollback`
    #[cfg(unix)]
    #[test]
    #[ignore = "prints memory and timings; run by hand"]
    fn memory_of_the_scrollback() {
        let rss = || {
            let pid = std::process::id().to_string();
            let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output();
            let kib = String::from_utf8(out.unwrap().stdout).unwrap();
            kib.trim().parse::<f64>().unwrap() / 1024.0
        };
        println!("a cell: {} bytes", std::mem::size_of::<Cell>());
        for columns in [80, 160, 240] {
            for lines in [1_000, 10_000, 100_000] {
                let before = rss();
                let mut term = term(columns, 50, lines, "");
                let empty = rss() - before;
                let started = std::time::Instant::now();
                for i in 0..lines + 50 {
                    print(&mut term, &format!("{i:06} {}\r\n", "some output ".repeat(6)));
                }
                let filled = started.elapsed();
                let full = rss() - before;
                let started = std::time::Instant::now();
                term.resize(alacritty_terminal::term::test::TermSize::new(columns - 20, 50));
                let resized = started.elapsed();
                println!(
                    "{columns} columns, {lines} lines: {empty:.1} MiB empty, {full:.1} full (filled in \
                     {filled:?}), narrowed in {resized:?}"
                );
            }
        }
    }

    /// `cargo test --release -p iced_term -- --ignored --nocapture time_of_a_search`
    #[test]
    #[ignore = "prints timings; run by hand"]
    fn time_of_a_search() {
        for lines in [1_000, 10_000, 100_000] {
            let mut term = term(160, 50, lines, "");
            for i in 0..lines + 50 {
                print(&mut term, &format!("{i:06} {}\r\n", "some output ".repeat(8)));
            }
            for pattern in ["absent", "(?i)absent", "output", "0{4}1"] {
                let started = std::time::Instant::now();
                let found = find(&mut term, &re(pattern), Seek::Here);
                let all = started.elapsed();
                let started = std::time::Instant::now();
                let on_screen = visible(&term, &re(pattern)).len();
                println!(
                    "{lines} lines, {pattern}: {} in {all:?}; {on_screen} on screen in {:?}",
                    found.total,
                    started.elapsed()
                );
            }
        }
    }
}
