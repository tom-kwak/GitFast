//! Conflict markers in a work tree file: parsing them into blocks and
//! writing the file back with a chosen side per block.
//!
//! Supports the default `merge` style and `diff3`/`zdiff3` (with the
//! `|||||||` base section). Pure and UI-independent.

/// Which version to keep for a conflict block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    /// Ours followed by theirs.
    Both,
    /// Theirs followed by ours.
    BothTheirsFirst,
    Base,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Text outside conflicts, kept as is.
    Common(String),
    Conflict(Block),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Label after `<<<<<<<` (e.g. `HEAD`).
    pub ours_label: String,
    /// Label after `>>>>>>>` (e.g. `feature`).
    pub theirs_label: String,
    pub ours: String,
    /// Present with the diff3 conflict style.
    pub base: Option<String>,
    pub theirs: String,
    /// The block exactly as it is in the file (markers, labels and line
    /// endings included), written back when no side is chosen.
    raw: String,
}

impl Block {
    /// The block as the file has it, markers included.
    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn resolve(&self, choice: Choice) -> String {
        match choice {
            Choice::Ours => self.ours.clone(),
            Choice::Theirs => self.theirs.clone(),
            Choice::Both => format!("{}{}", self.ours, self.theirs),
            Choice::BothTheirsFirst => format!("{}{}", self.theirs, self.ours),
            Choice::Base => self.base.clone().unwrap_or_default(),
        }
    }
}

/// Splits file content into common text and conflict blocks. Text inside
/// blocks keeps its line endings. Returns `None` when the markers are
/// malformed (e.g. a `<<<<<<<` without `>>>>>>>`), so callers can fall back
/// to plain editing.
pub fn parse(text: &str) -> Option<Vec<Segment>> {
    parse_with_width(text, 7)
}

/// [`parse`] with the marker width of the file, which has no other source
/// for telling a marker from a line of the file that looks like one.
pub fn parse_with_width(text: &str, width: usize) -> Option<Vec<Segment>> {
    parse_with_sources(text, width, [None; 3])
}

/// The label after a marker line of exactly `width` times `m`.
fn marker_label(line: &str, m: u8, width: usize) -> Option<&str> {
    let prefix = line.as_bytes().iter().take_while(|b| **b == m).count();
    (prefix == width)
        .then(|| &line[prefix..])
        .filter(|rest| rest.is_empty() || rest.starts_with([' ', '\n', '\r']))
        .map(str::trim)
}

/// [`parse_with_width`], checked against the file's versions (`sources`:
/// base, ours and theirs from the index).
///
/// A block can hold a line of the file that looks like a separator (a
/// Markdown or RST heading underlined with seven `=`). Then only the split
/// whose parts are really in the versions is taken. `None` when no single
/// split fits: a wrong guess would drop or mix lines of the file.
pub fn parse_with_sources(
    text: &str,
    width: usize,
    sources: [Option<&str>; 3],
) -> Option<Vec<Segment>> {
    let versions = sources.map(|s| s.map(|s| s.lines().collect::<Vec<_>>()));
    let mut segments = Vec::new();
    let mut common = String::new();
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let Some(ours_label) = marker_label(line, b'<', width) else {
            common.push_str(line);
            continue;
        };
        if !common.is_empty() {
            segments.push(Segment::Common(std::mem::take(&mut common)));
        }
        let mut raw = line.to_owned();
        let mut body = Vec::new();
        let mut separated = false;
        let theirs_label = loop {
            let line = lines.next()?;
            raw.push_str(line);
            if separated && let Some(label) = marker_label(line, b'>', width) {
                break label;
            }
            separated |= marker_label(line, b'=', width).is_some();
            body.push(line);
        };
        let (bar, separator) = split_block(&body, width, &versions)?;
        segments.push(Segment::Conflict(Block {
            ours_label: ours_label.to_owned(),
            theirs_label: theirs_label.to_owned(),
            ours: body[..bar.unwrap_or(separator)].concat(),
            base: bar.map(|bar| body[bar + 1..separator].concat()),
            theirs: body[separator + 1..].concat(),
            raw,
        }));
    }
    if !common.is_empty() {
        segments.push(Segment::Common(common));
    }
    Some(segments)
}

/// Where the lines of a block divide: its base marker, if any, and its
/// separator. See [`parse_with_sources`].
fn split_block(
    body: &[&str],
    width: usize,
    versions: &[Option<Vec<&str>>; 3],
) -> Option<(Option<usize>, usize)> {
    let at = |m| {
        body.iter()
            .enumerate()
            .filter(move |(_, line)| marker_label(line, m, width).is_some())
            .map(|(i, _)| i)
    };
    let separators: Vec<_> = at(b'=').collect();
    let bars: Vec<_> = at(b'|')
        .take_while(|bar| separators.last().is_some_and(|last| bar < last))
        .collect();
    if let [separator] = separators[..]
        && bars.len() <= 1
    {
        return Some((bars.first().copied(), separator));
    }
    let holds = |version: usize, part: &[&str]| {
        let part: Vec<_> = part
            .iter()
            .map(|line| line.trim_end_matches(['\r', '\n']))
            .collect();
        part.is_empty()
            || versions[version].as_ref().is_some_and(|lines| {
                lines.windows(part.len()).any(|window| {
                    window
                        .iter()
                        .zip(&part)
                        .all(|(a, b)| a.trim_end_matches('\r') == *b)
                })
            })
    };
    let mut fits = separators
        .iter()
        .flat_map(|&separator| {
            std::iter::once(None)
                .chain(
                    bars.iter()
                        .copied()
                        .filter(move |bar| *bar < separator)
                        .map(Some),
                )
                .map(move |bar| (bar, separator))
        })
        .filter(|&(bar, separator)| {
            holds(1, &body[..bar.unwrap_or(separator)])
                && holds(2, &body[separator + 1..])
                && bar.is_none_or(|bar| holds(0, &body[bar + 1..separator]))
        });
    let only = fits.next()?;
    fits.next().is_none().then_some(only)
}

/// Lines of `text` that look like the marker between the sides. They can
/// also be the file's own, so [`has_markers`] does not count them.
pub fn separator_count(text: &str, width: usize) -> usize {
    text.lines()
        .filter(|line| marker_label(line, b'=', width).is_some())
        .count()
}

/// Also detects incomplete marker sections in an edited candidate.
pub fn has_markers(text: &str, width: usize) -> bool {
    text.lines().any(|line| {
        b"<>|".iter().copied().any(|marker| {
            let len = line.as_bytes().iter().take_while(|b| **b == marker).count();
            len == width && (line.len() == len || line.as_bytes()[len] == b' ')
        })
    })
}

pub fn conflict_count(segments: &[Segment]) -> usize {
    segments
        .iter()
        .filter(|s| matches!(s, Segment::Conflict(_)))
        .count()
}

/// Rebuilds the file. `choices[i]` resolves the i-th conflict; blocks
/// without a choice keep their markers so nothing is silently lost.
pub fn render(segments: &[Segment], choices: &[Option<Choice>]) -> String {
    let mut out = String::new();
    let mut n = 0;
    for s in segments {
        match s {
            Segment::Common(t) => out.push_str(t),
            Segment::Conflict(b) => {
                match choices.get(n).copied().flatten() {
                    Some(c) => out.push_str(&b.resolve(c)),
                    None => out.push_str(&b.raw),
                }
                n += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
fn a() {}
<<<<<<< HEAD
let x = 1;
=======
let x = 2;
>>>>>>> feature
fn b() {}
<<<<<<< HEAD
ours
||||||| base
base
=======
theirs
>>>>>>> feature
";

    #[test]
    fn parses_blocks_with_and_without_base() {
        let s = parse(TEXT).expect("parse");
        assert_eq!(conflict_count(&s), 2);
        let Segment::Conflict(b) = &s[1] else {
            panic!("conflict")
        };
        assert_eq!(
            (b.ours_label.as_str(), b.theirs_label.as_str()),
            ("HEAD", "feature")
        );
        assert_eq!(
            (b.ours.as_str(), b.theirs.as_str()),
            ("let x = 1;\n", "let x = 2;\n")
        );
        assert_eq!(b.base, None);
        let Segment::Conflict(b2) = &s[3] else {
            panic!("conflict")
        };
        assert_eq!(b2.base.as_deref(), Some("base\n"));
    }

    #[test]
    fn renders_choices_and_keeps_unresolved_markers() {
        let s = parse(TEXT).expect("parse");
        let out = render(&s, &[Some(Choice::Theirs), Some(Choice::Both)]);
        assert_eq!(out, "fn a() {}\nlet x = 2;\nfn b() {}\nours\ntheirs\n");
        let partial = render(&s, &[Some(Choice::Ours), None]);
        assert!(
            partial.contains("let x = 1;")
                && partial.contains(
                    "<<<<<<< HEAD\nours\n||||||| base\nbase\n=======\ntheirs\n>>>>>>> feature\n"
                )
        );
        assert_eq!(parse(&partial).map(|s| conflict_count(&s)), Some(1));
    }

    #[test]
    fn unresolved_blocks_are_written_back_unchanged() {
        // Labels, the base label and CRLF line endings all survive.
        let text = "a\r\n<<<<<<< HEAD\r\nx\r\n||||||| merged common\r\nb\r\n=======\r\ny\r\n>>>>>>> topic\r\nz\r\n";
        let s = parse(text).expect("parse");
        assert_eq!(render(&s, &[None]), text);
    }

    #[test]
    fn malformed_markers_are_rejected() {
        assert!(parse("<<<<<<< HEAD\nx\n").is_none());
        assert_eq!(parse("no conflicts\n").map(|s| conflict_count(&s)), Some(0));
        // A line merely starting with the marker characters is not a marker.
        assert_eq!(
            parse("<<<<<<<<< not a marker\n").map(|s| conflict_count(&s)),
            Some(0)
        );
    }
    #[test]
    fn a_heading_that_looks_like_a_separator_stays_in_its_side() {
        let text = "<<<<<<< HEAD\nInstall\n=======\nours text\n=======\nTheirs!\n>>>>>>> t\n";
        let ours = "Install\n=======\nours text\n";
        let block = |sources| match parse_with_sources(text, 7, sources)?.pop()? {
            Segment::Conflict(block) => Some((block.ours, block.theirs)),
            Segment::Common(_) => None,
        };
        assert_eq!(
            block([Some("base\n"), Some(ours), Some("Theirs!\n")]),
            Some((ours.to_owned(), "Theirs!\n".to_owned()))
        );
        // The same lines, with the heading on the other side.
        let theirs = "ours text\n=======\nTheirs!\n";
        assert_eq!(
            block([None, Some("Install\n"), Some(theirs)]),
            Some(("Install\n".to_owned(), theirs.to_owned()))
        );
        // Nothing to tell them apart by: no guess.
        assert_eq!(block([None; 3]), None);
        // CRLF in the file, LF in the index (core.autocrlf).
        let crlf = text.replace('\n', "\r\n");
        let parsed = parse_with_sources(&crlf, 7, [None, Some(ours), Some("Theirs!\n")])
            .expect("one split fits");
        assert_eq!(
            render(&parsed, &[Some(Choice::Ours)]),
            ours.replace('\n', "\r\n")
        );
    }

    #[test]
    fn a_heading_in_the_base_section_stays_in_the_base() {
        let base = "Old\n=======\n";
        let text = format!("<<<<<<< HEAD\na\n||||||| b\n{base}=======\nc\n>>>>>>> t\n");
        let parsed = parse_with_sources(&text, 7, [Some(base), Some("a\n"), Some("c\n")])
            .expect("one split fits");
        assert_eq!(render(&parsed, &[Some(Choice::Base)]), base);
        assert_eq!(render(&parsed, &[Some(Choice::Theirs)]), "c\n");
    }
}
