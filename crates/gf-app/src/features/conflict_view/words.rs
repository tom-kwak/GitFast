//! Conflicts word by word: which words of a line changed, and conflicts
//! whose sides changed different words, which can be put together.

use std::ops::Range;

use gf_git::merge3::{self, Origin};

use super::model::line_hunks;

/// More than this is not compared by word: it happens while drawing.
const MAX_BYTES: usize = 16 * 1024;
/// The same for putting a conflict together, done once when the file loads.
const MAX_MERGED: usize = 256 * 1024;

/// `text` cut into words, runs of blanks, line ends and single signs. A
/// number is one word, with its decimal point.
fn words(text: &str) -> Vec<&str> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Blank,
        End,
        Sign,
    }
    let class = |c: char| match c {
        '\n' | '\r' => Class::End,
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        c if c.is_whitespace() => Class::Blank,
        _ => Class::Sign,
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut last: Option<(Class, char)> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let digit = |c: char| c.is_ascii_digit();
        let point = c == '.'
            && last.is_some_and(|(_, before)| digit(before))
            && chars.peek().is_some_and(|(_, after)| digit(*after));
        let now = if point { Class::Word } else { class(c) };
        let joins = last.is_some_and(|(before, char)| {
            before == now && now != Class::Sign && (now != Class::End || char == '\r')
        });
        if at > start && !joins {
            out.push(&text[start..at]);
            start = at;
        }
        last = Some((now, c));
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Both changes to `base` in one text, when they are to different words
/// with an unchanged one between them.
pub(super) fn merged(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if base.len() + ours.len() + theirs.len() > MAX_MERGED {
        return None;
    }
    let [base, ours, theirs] = [base, ours, theirs].map(words);
    let mut out = String::new();
    for chunk in merge3::compare(&base, &ours, &theirs) {
        out.extend(
            match chunk.origin {
                Origin::Conflict => return None,
                Origin::Theirs => &theirs[chunk.theirs],
                _ => &ours[chunk.ours],
            }
            .iter()
            .copied(),
        );
    }
    Some(out)
}

/// The bytes of each line of `a` and of `b` that the other does not have.
pub(super) fn differences(a: &[&str], b: &[&str]) -> [Vec<Vec<Range<usize>>>; 2] {
    let size = |lines: &[&str]| lines.iter().map(|line| line.len() + 1).sum::<usize>();
    let none = |lines: &[&str]| vec![Vec::new(); lines.len()];
    if a.is_empty() || b.is_empty() || size(a) + size(b) > MAX_BYTES {
        return [none(a), none(b)];
    }
    let texts = [a, b].map(|lines| lines.join("\n"));
    let [before, after] = texts.each_ref().map(|text| words(text));
    let hunks = line_hunks(&before, &after);
    let spread = |lines: &[&str], words: &[&str], changed: Vec<Range<usize>>| {
        let mut out = none(lines);
        let (mut line, mut column) = (0, 0);
        let mut changed = changed.into_iter().peekable();
        for (at, word) in words.iter().enumerate() {
            while changed.next_if(|range| range.end <= at).is_some() {}
            // With the stray `\r` of a line, it is one word.
            if word.ends_with('\n') {
                line += 1;
                column = 0;
                continue;
            }
            let end = column + word.len();
            if changed.peek().is_some_and(|range| range.contains(&at)) {
                let ranges: &mut Vec<Range<usize>> = &mut out[line];
                match ranges.last_mut().filter(|last| last.end == column) {
                    Some(last) => last.end = end,
                    None => ranges.push(column..end),
                }
            }
            column = end;
        }
        // Blanks at the ends say nothing.
        for (line, ranges) in lines.iter().zip(&mut out) {
            for range in ranges.iter_mut() {
                let part = &line[range.clone()];
                range.start += part.len() - part.trim_start().len();
                range.end = range.start + part.trim().len();
            }
            ranges.retain(|range| !range.is_empty());
        }
        out
    };
    let (old, new) = hunks.into_iter().unzip();
    [spread(a, &before, old), spread(b, &after, new)]
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_into_words_without_losing_any() {
        let text = "let a_1 = f(가격,  2);\r\n\n";
        let cut = words(text);
        assert_eq!(cut.concat(), text);
        assert_eq!(
            cut,
            [
                "let", " ", "a_1", " ", "=", " ", "f", "(", "가격", ",", "  ", "2", ")", ";",
                "\r\n", "\n"
            ]
        );
    }

    #[test]
    fn a_number_is_one_word_and_a_method_call_is_not() {
        assert_eq!(words("1.25 a1.b"), ["1.25", " ", "a1", ".", "b"]);
    }

    #[test]
    fn indentation_alone_is_not_a_difference() {
        let [old, new] = differences(&["    a"], &["    a", "    b c"]);
        assert_eq!(old, [Vec::<Range<usize>>::new()]);
        assert_eq!(new, [vec![], vec![4..7]]);
    }

    #[test]
    fn changes_to_different_words_go_together() {
        assert_eq!(
            merged(
                "log(\"done\", 1);\n",
                "log(\"finished\", 1);\n",
                "log(\"done\", 2);\n"
            )
            .as_deref(),
            Some("log(\"finished\", 2);\n")
        );
        assert_eq!(merged("a = 1\n", "a = 2\n", "a = 3\n"), None);
        assert_eq!(merged("a\n", "", "b\n"), None, "deleted and changed");
    }

    #[test]
    fn a_stray_carriage_return_ends_no_line() {
        let [ours, theirs] = differences(&["a\r", "b"], &["a\r", "c"]);
        assert_eq!(ours, [vec![], vec![0..1]]);
        assert_eq!(theirs, [vec![], vec![0..1]]);
    }

    #[test]
    fn differences_are_the_changed_words_of_each_line() {
        let [ours, theirs] = differences(&["x = 1;", "same"], &["x = 20;", "same", "more"]);
        assert_eq!(ours, [vec![4..5], vec![]]);
        assert_eq!(theirs, [vec![4..6], vec![], vec![0..4]]);
    }
}
