//! The log of a CI job, as plain lines.

use gf_hosting::model::JobId;

use super::Load;
use crate::widgets::virtual_list::{ScrollPos, columns};

/// Longer lines are cut: one of a minified file would make the text wider
/// than anything can draw.
const LINE_CHARS: usize = 2_000;

/// The open log of the checks section.
#[derive(Debug)]
pub(super) struct JobLog {
    pub job: JobId,
    pub name: String,
    pub text: Load<Lines>,
    pub scroll: ScrollPos,
}

#[derive(Debug, Clone, Default)]
pub struct Lines {
    pub lines: Vec<String>,
    /// Of the widest one.
    pub columns: usize,
}

impl Lines {
    pub fn parse(log: &str) -> Self {
        let lines: Vec<String> = log.lines().map(plain).collect();
        Self {
            columns: lines.iter().map(|line| columns(line)).max().unwrap_or(0),
            lines,
        }
    }
}

/// `line` as a terminal would leave it: without its colors, and only what
/// was written last where a `\r` went back to its start.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.trim_end_matches('\r').chars();
    let mut count = 0;
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            '\r' => {
                out.clear();
                count = 0;
            }
            _ if count >= LINE_CHARS => {}
            '\t' => {
                out.push_str("    ");
                count += 4;
            }
            c if c.is_control() => {}
            c => {
                out.push(c);
                count += 1;
            }
        }
    }
    if count >= LINE_CHARS {
        out.push('…');
    }
    out
}

/// Past an escape sequence, whose `ESC` was read: `[…m` up to its letter,
/// `]…` up to the bell or `ESC \`, else one character.
fn skip_escape(chars: &mut std::str::Chars<'_>) {
    match chars.next() {
        Some('[') => {
            chars.find(|c| ('\u{40}'..='\u{7e}').contains(c));
        }
        Some(']') => {
            let mut before = ' ';
            chars.find(|&c| {
                let end = c == '\u{7}' || (before == '\u{1b}' && c == '\\');
                before = c;
                end
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_read_as_the_terminal_showed_it() {
        let log = "\u{1b}[0Ksection_start:1:build\r\u{1b}[0K\u{1b}[32;1mBuilding\u{1b}[0m\r\n\
                   10%\r50%\r100%\n\
                   \u{1b}]8;;http://x\u{1b}\\link\u{1b}]0;t\u{7}!\n\ta";
        let lines = Lines::parse(log);
        assert_eq!(lines.lines, ["Building", "100%", "link!", "    a"]);
        assert_eq!(lines.columns, 8);
    }

    #[test]
    fn a_very_long_line_is_cut() {
        let lines = Lines::parse(&"x".repeat(LINE_CHARS * 2));
        assert_eq!(lines.lines[0].chars().count(), LINE_CHARS + 1);
    }
}
