use std::num::NonZeroU32;
use std::path::PathBuf;

/// How a file changed between the two sides of a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileChange {
    Added,
    Deleted,
    Modified,
    /// `similarity` is git's 0–100 similarity index.
    Renamed {
        similarity: u8,
    },
    Copied {
        similarity: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// One line of a hunk. Its text lives in the hunk's buffer: read it with
/// [`Hunk::content`] or [`Hunk::iter`]. A diff of a large rewrite has
/// hundreds of thousands of lines, and a `String` each tripled the memory
/// of the text itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// Followed by `\ No newline at end of file`.
    pub no_newline_at_eof: bool,
    /// Line numbers start at 1, so `None` costs no extra space.
    old_lineno: Option<NonZeroU32>,
    new_lineno: Option<NonZeroU32>,
    /// Byte range of the text in [`Hunk`]'s buffer.
    start: u32,
    len: u32,
}

impl DiffLine {
    pub fn old_lineno(&self) -> Option<u32> {
        self.old_lineno.map(NonZeroU32::get)
    }

    pub fn new_lineno(&self) -> Option<u32> {
        self.new_lineno.map(NonZeroU32::get)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// Function/section context git prints after the second `@@`.
    pub section: String,
    pub lines: Vec<DiffLine>,
    /// Text of every line, one after the other.
    text: String,
}

impl Hunk {
    pub fn new(
        old_start: u32,
        old_lines: u32,
        new_start: u32,
        new_lines: u32,
        section: String,
    ) -> Self {
        Self {
            old_start,
            old_lines,
            new_start,
            new_lines,
            section,
            lines: Vec::new(),
            text: String::new(),
        }
    }

    /// Appends a line. `content` is without the leading `+`/`-`/` ` marker
    /// and without the trailing newline.
    ///
    /// # Panics
    /// When the hunk's text passes 4 GiB (diffs are refused far earlier,
    /// see `gf_git::DIFF_LIMIT`).
    pub fn push_line(
        &mut self,
        kind: LineKind,
        content: &str,
        old_lineno: Option<u32>,
        new_lineno: Option<u32>,
    ) {
        let offset = |n: usize| u32::try_from(n).unwrap_or_else(|_| panic!("hunk text over 4 GiB"));
        let start = offset(self.text.len());
        self.text.push_str(content);
        self.lines.push(DiffLine {
            kind,
            no_newline_at_eof: false,
            old_lineno: old_lineno.and_then(NonZeroU32::new),
            new_lineno: new_lineno.and_then(NonZeroU32::new),
            start,
            len: offset(content.len()),
        });
    }

    /// Text of `line` (one of this hunk's lines), without the marker and
    /// without the trailing newline.
    pub fn content(&self, line: &DiffLine) -> &str {
        let start = line.start as usize;
        self.text
            .get(start..start + line.len as usize)
            .unwrap_or_default()
    }

    /// Each line with its text.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&DiffLine, &str)> + Clone {
        self.lines.iter().map(|l| (l, self.content(l)))
    }

    /// Gives back the room left over from appending.
    pub fn shrink_to_fit(&mut self) {
        self.lines.shrink_to_fit();
        self.text.shrink_to_fit();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// `None` when the file was added.
    pub old_path: Option<PathBuf>,
    /// `None` when the file was deleted.
    pub new_path: Option<PathBuf>,
    pub change: FileChange,
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
}

impl FileDiff {
    /// The path to show for this entry (new path, or old path if deleted).
    pub fn display_path(&self) -> Option<&PathBuf> {
        self.new_path.as_ref().or(self.old_path.as_ref())
    }

    /// A submodule (gitlink): its diff is a `Subproject commit <id>` line
    /// per side (`<id>-dirty` when its work tree has changes). Patches
    /// cannot change it; it is put back by checking out the recorded commit.
    pub fn is_submodule(&self) -> bool {
        let gitlink = |m: &Option<String>| m.as_deref() == Some("160000");
        gitlink(&self.old_mode)
            || gitlink(&self.new_mode)
            || self.hunks.iter().flat_map(Hunk::iter).any(|(l, text)| {
                l.kind != LineKind::Context && text.starts_with("Subproject commit ")
            })
    }

    pub fn mode_changed(&self) -> bool {
        matches!((&self.old_mode, &self.new_mode), (Some(a), Some(b)) if a != b)
    }

    /// `(added, removed)` line counts.
    pub fn line_stats(&self) -> (usize, usize) {
        self.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .fold((0, 0), |(a, r), l| match l.kind {
                LineKind::Added => (a + 1, r),
                LineKind::Removed => (a, r + 1),
                LineKind::Context => (a, r),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_their_text_from_the_hunk() {
        let mut h = Hunk::new(1, 2, 1, 2, String::new());
        h.push_line(LineKind::Context, "same", Some(1), Some(1));
        h.push_line(LineKind::Removed, "", Some(2), None);
        h.push_line(LineKind::Added, "new ü", None, Some(2));
        h.lines[2].no_newline_at_eof = true;
        h.shrink_to_fit();

        let texts: Vec<_> = h.iter().map(|(_, text)| text).collect();
        assert_eq!(texts, ["same", "", "new ü"]);
        assert_eq!(h.content(&h.lines[2]), "new ü");
        assert_eq!(
            (h.lines[1].old_lineno(), h.lines[1].new_lineno()),
            (Some(2), None)
        );
        assert_eq!(h.lines[2].new_lineno(), Some(2));
        assert!(h.lines[2].no_newline_at_eof);
    }

    #[test]
    fn a_line_is_a_few_words_not_a_string() {
        // 600 000 lines of a 10 MB rewrite: 20 bytes each beside the text,
        // where a `String` per line came to about 110.
        assert!(std::mem::size_of::<DiffLine>() <= 20);
    }
}
