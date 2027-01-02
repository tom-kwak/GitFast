//! Text search across the files of a repository (`git grep`), for Find in
//! Files: the working tree's tracked and untracked files, `.gitignore`d
//! and binary files left out. A bare repository has no files on disk, so
//! its `HEAD` tree is searched instead.

use std::path::{Path, PathBuf};

use gf_core::{GfError, Result};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::backend::{CliBackend, LogOps};
use crate::cli::parse::{bytes_to_path, split_records};
use crate::cli::{LineLimit, RunOptions};

/// Most matching lines one search returns (one more is read to tell that
/// there were more).
pub const GREP_LIMIT: usize = 2000;

/// Bytes kept of each matching line: enough for any line of code, while a
/// minified file's one huge line costs no more than this.
pub const GREP_LINE_BYTES: usize = 4096;

/// The revision searched in a bare repository.
const BARE_REVISION: &str = "HEAD";
/// Threads git reads files with. Its default, one per core, is slower:
/// most of the time goes to opening files, where they wait for each other
/// (a 10-core Mac, 30,000 source files: 780 ms, with four 500 ms; 100,000
/// small ones: 2.5 s, with four 1.3 s).
const GREP_THREADS: &str = "--threads=4";
/// Paths one listing has at most: a longer one (a huge monorepo) is cut
/// instead of failing, and says so ([`FileList::truncated`]).
pub const FILE_LIST_LIMIT: usize = 200_000;

/// What to search for, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrepQuery {
    pub pattern: String,
    /// Off: letters match in either case.
    pub case_sensitive: bool,
    /// Matches only where the pattern is a whole word.
    pub whole_word: bool,
    /// The pattern is an extended regular expression; off: literal text.
    pub regex: bool,
    /// Git pathspecs limiting the files searched (`*.rs`, `:!tests/`);
    /// empty: every file.
    pub paths: Vec<String>,
}

impl GrepQuery {
    fn to_args(&self, bare: bool) -> Vec<String> {
        let mut args: Vec<String> = [
            "grep",
            "-z",
            "-n",
            "--column",
            "-I",
            "--no-color",
            // `submodule.recurse` would turn it on, and git refuses it
            // together with `--untracked`.
            "--no-recurse-submodules",
            GREP_THREADS,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if !bare {
            // Untracked files too, still without the ignored ones.
            args.extend(["--untracked".into(), "--exclude-standard".into()]);
        }
        if !self.case_sensitive {
            args.push("-i".into());
        }
        if self.whole_word {
            args.push("-w".into());
        }
        args.push(if self.regex { "-E" } else { "-F" }.into());
        args.push("-e".into());
        args.push(self.pattern.clone());
        if bare {
            args.push(BARE_REVISION.into());
        }
        args.push("--".into());
        args.extend(self.paths.iter().cloned());
        args
    }
}

/// One matching line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepMatch {
    /// Relative to the top of the working tree.
    pub path: PathBuf,
    /// 1-based.
    pub line: u32,
    /// 1-based byte offset of the first match in the line.
    pub column: u32,
    /// The line, without its line ending; at most [`GREP_LINE_BYTES`]
    /// (lossily decoded if not UTF-8).
    pub text: String,
}

/// The matches of one search, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrepResult {
    /// At most [`GREP_LIMIT`].
    pub matches: Vec<GrepMatch>,
    /// More lines matched than were returned.
    pub truncated: bool,
}

/// The files of a repository, in path order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileList {
    /// At most [`FILE_LIST_LIMIT`].
    pub files: Vec<PathBuf>,
    /// There are more files than were listed.
    pub truncated: bool,
}

/// What the ignore rules keep out of [`FileList`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnoredFiles {
    /// Ignored files in folders that are not ignored as a whole.
    pub files: Vec<PathBuf>,
    /// Folders ignored as a whole. What is in them is not listed: a build
    /// output can hold more files than the repository.
    pub folders: Vec<PathBuf>,
}

fn parse_ignored(out: &[u8]) -> IgnoredFiles {
    let mut ignored = IgnoredFiles::default();
    for record in split_records(out, 0).take(FILE_LIST_LIMIT) {
        match record.strip_suffix(b"/") {
            Some(folder) => ignored.folders.push(bytes_to_path(folder)),
            None => ignored.files.push(bytes_to_path(record)),
        }
    }
    ignored
}

/// Parses `git grep -z -n --column` output: `path\0line\0column\0text\n`.
/// `prefix` is taken off the paths (`HEAD:` when a tree was searched).
/// Records that do not have that shape are skipped.
pub fn parse_grep(out: &[u8], prefix: &str) -> Vec<GrepMatch> {
    out.split(|&b| b == b'\n')
        .filter_map(|record| {
            let mut fields = record.splitn(4, |&b| b == 0);
            let path = fields.next()?;
            let line = parse_number(fields.next()?)?;
            let column = parse_number(fields.next()?)?;
            let text = fields.next()?;
            let path = path.strip_prefix(prefix.as_bytes()).unwrap_or(path);
            let text = text.strip_suffix(b"\r").unwrap_or(text);
            Some(GrepMatch {
                path: bytes_to_path(path),
                line,
                column,
                text: String::from_utf8_lossy(text).into_owned(),
            })
        })
        .collect()
}

fn parse_number(field: &[u8]) -> Option<u32> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// The paths in `git ls-files -z` (or `grep -l -z`) output, each once (a
/// conflicted file is listed once per stage), without `prefix` (grep's
/// `HEAD:`).
pub fn parse_file_list(out: &[u8], prefix: &[u8]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for record in split_records(out, 0) {
        let path = bytes_to_path(record.strip_prefix(prefix).unwrap_or(record));
        if paths.last() != Some(&path) {
            paths.push(path);
        }
    }
    paths
}

impl CliBackend {
    /// The files Find in Files searches, whatever their content: the
    /// working tree's tracked and not-ignored untracked files (`HEAD`'s in
    /// a bare repository), within the `paths` pathspecs, in path order.
    /// Files deleted from the disk but still tracked are listed too.
    pub(crate) async fn searched_files(
        &self,
        paths: &[String],
        cancel: CancellationToken,
    ) -> Result<FileList> {
        let bare = self.handle().is_bare();
        if bare && !self.head_exists().await? {
            return Ok(FileList::default());
        }
        // `ls-tree` takes no pathspec magic (`:!x`) nor globs: in a bare
        // repository, grep lists the files of HEAD that a mask selects.
        let mut args: Vec<String> = if bare {
            [
                "grep",
                "-l",
                "-z",
                "--no-color",
                "--no-recurse-submodules",
                "-e",
                "",
                BARE_REVISION,
            ]
            .map(str::to_owned)
            .to_vec()
        } else {
            [
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ]
            .map(str::to_owned)
            .to_vec()
        };
        args.push("--".into());
        args.extend(paths.iter().cloned());
        // grep's exit code 1: no file (an empty mask match).
        let cmd = self.command(args).read_only().allow_failure();
        let out = self
            .runner()
            .run_with(
                &cmd,
                RunOptions {
                    cancel: Some(cancel),
                    line_limit: Some(LineLimit {
                        // One more tells that there were more.
                        lines: FILE_LIST_LIMIT + 1,
                        line_bytes: 4096,
                        separator: 0,
                    }),
                    ..RunOptions::default()
                },
            )
            .await?;
        if !matches!(out.exit_code, Some(0 | 1) | None) {
            let reason = out.stderr.trim();
            return Err(GfError::Other(
                reason.strip_prefix("fatal: ").unwrap_or(reason).to_owned(),
            ));
        }
        let prefix = if bare {
            format!("{BARE_REVISION}:")
        } else {
            String::new()
        };
        let read = split_records(&out.stdout, 0).count();
        let mut files = parse_file_list(&out.stdout, prefix.as_bytes());
        // `--cached` and `--others` each list in path order.
        files.sort();
        files.dedup();
        files.truncate(FILE_LIST_LIMIT);
        Ok(FileList {
            files,
            truncated: read > FILE_LIST_LIMIT,
        })
    }

    /// The untracked files the ignore rules leave out of
    /// [`Self::searched_files`]; none in a bare repository.
    pub(crate) async fn ignored_files(&self) -> Result<IgnoredFiles> {
        if self.handle().is_bare() {
            return Ok(IgnoredFiles::default());
        }
        let cmd = self
            .command([
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ])
            .read_only();
        let options = RunOptions {
            line_limit: Some(LineLimit {
                lines: FILE_LIST_LIMIT,
                line_bytes: 4096,
                separator: 0,
            }),
            ..RunOptions::default()
        };
        let out = self.runner().run_with(&cmd, options).await?;
        Ok(parse_ignored(&out.stdout))
    }

    /// The folders with nothing tracked in them that the ignore rules do
    /// not leave out. The empty ones among them are in no list of files.
    pub(crate) async fn untracked_folders(&self) -> Result<Vec<PathBuf>> {
        if self.handle().is_bare() {
            return Ok(Vec::new());
        }
        let cmd = self
            .command([
                "ls-files",
                "-z",
                "--others",
                "--exclude-standard",
                "--directory",
            ])
            .read_only();
        let options = RunOptions {
            line_limit: Some(LineLimit {
                lines: FILE_LIST_LIMIT,
                line_bytes: 4096,
                separator: 0,
            }),
            ..RunOptions::default()
        };
        let out = self.runner().run_with(&cmd, options).await?;
        Ok(split_records(&out.stdout, 0)
            .filter_map(|record| record.strip_suffix(b"/"))
            .take(FILE_LIST_LIMIT)
            .map(bytes_to_path)
            .collect())
    }

    /// Whether the ignore rules leave `path` out. A tracked file is not.
    pub(crate) async fn is_ignored(&self, path: &Path) -> Result<bool> {
        let cmd = self
            .command(["check-ignore", "-q", "--"])
            .arg(path)
            .read_only()
            .allow_failure();
        let out = self.runner().run_with(&cmd, RunOptions::default()).await?;
        match out.exit_code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(GfError::Other(out.stderr.trim().to_owned())),
        }
    }

    /// Lines of the working tree's files (`HEAD` in a bare repository) that
    /// match `query`. Stops reading at [`GREP_LIMIT`] lines. No match is
    /// an empty result; an invalid pattern is an error with git's reason.
    /// `found` receives the same matches, in order, as git finds them.
    pub(crate) async fn grep(
        &self,
        query: &GrepQuery,
        cancel: CancellationToken,
        found: Option<mpsc::UnboundedSender<Vec<GrepMatch>>>,
    ) -> Result<GrepResult> {
        if query.pattern.is_empty() || query.pattern.contains('\n') {
            return Ok(GrepResult::default());
        }
        let bare = self.handle().is_bare();
        let cmd = self
            .command(query.to_args(bare))
            .read_only()
            .allow_failure();
        let prefix = if bare {
            format!("{BARE_REVISION}:")
        } else {
            String::new()
        };
        let (lines, mut read) = mpsc::unbounded_channel::<Vec<u8>>();
        let options = RunOptions {
            cancel: Some(cancel),
            line_limit: Some(LineLimit {
                lines: GREP_LIMIT + 1,
                line_bytes: GREP_LINE_BYTES,
                separator: b'\n',
            }),
            lines: found.is_some().then_some(lines),
            ..RunOptions::default()
        };
        let mut room = GREP_LIMIT;
        let mut forward = |lines: Vec<u8>| {
            let mut matches = parse_grep(&lines, &prefix);
            matches.truncate(room);
            room -= matches.len();
            if let Some(found) = found.as_ref().filter(|_| !matches.is_empty()) {
                let _ = found.send(matches);
            }
        };
        let run = self.runner().run_with(&cmd, options);
        tokio::pin!(run);
        let out = loop {
            tokio::select! {
                Some(lines) = read.recv() => forward(lines),
                out = &mut run => break out?,
            }
        };
        // Everything git wrote was sent before the run ended.
        while let Ok(lines) = read.try_recv() {
            forward(lines);
        }
        match out.exit_code {
            Some(0) => {}
            // Nothing matched (stderr may still hold warnings, such as an
            // untracked folder git could not read).
            Some(1) => return Ok(GrepResult::default()),
            // A bare repository without commits has no tree to search.
            _ if bare && !self.head_exists().await? => return Ok(GrepResult::default()),
            _ => {
                let reason = out.stderr.trim();
                let reason = reason.strip_prefix("fatal: ").unwrap_or(reason);
                return Err(GfError::Other(if reason.is_empty() {
                    "git grep failed".to_owned()
                } else {
                    reason.to_owned()
                }));
            }
        }
        let mut matches = parse_grep(&out.stdout, &prefix);
        let truncated = matches.len() > GREP_LIMIT;
        matches.truncate(GREP_LIMIT);
        Ok(GrepResult { matches, truncated })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths_lines_columns_and_text() {
        let out = b"a.txt\x001\x001\x00hello World\na.txt\x002\x007\x00  say hello\r\n\
sub/\xed\x95\x9c \xea\xb8\x80.txt\x001\x003\x00x hello\n";
        let matches = parse_grep(out, "");
        assert_eq!(
            matches,
            [
                GrepMatch {
                    path: "a.txt".into(),
                    line: 1,
                    column: 1,
                    text: "hello World".into(),
                },
                GrepMatch {
                    path: "a.txt".into(),
                    line: 2,
                    column: 7,
                    text: "  say hello".into(),
                },
                GrepMatch {
                    path: "sub/한 글.txt".into(),
                    line: 1,
                    column: 3,
                    text: "x hello".into(),
                },
            ]
        );
    }

    #[test]
    fn file_lists_name_each_file_once() {
        let files = parse_file_list("a.rs\0c.rs\0c.rs\0c.rs\0한 글.txt\0".as_bytes(), b"");
        assert_eq!(
            files,
            [
                PathBuf::from("a.rs"),
                PathBuf::from("c.rs"),
                PathBuf::from("한 글.txt")
            ]
        );
        assert_eq!(
            parse_file_list(b"HEAD:src/a.rs\0", b"HEAD:"),
            [PathBuf::from("src/a.rs")]
        );
    }

    #[test]
    fn tree_prefixes_are_dropped_and_broken_records_skipped() {
        let out = b"HEAD:src/a.rs\x0010\x002\x00 x\nno fields\nHEAD:b\x00x\x001\x00y\n";
        let matches = parse_grep(out, "HEAD:");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path.as_path(), std::path::Path::new("src/a.rs"));
        assert_eq!((matches[0].line, matches[0].column), (10, 2));
    }

    #[test]
    fn options_become_flags_and_the_pattern_never_an_option() {
        let query = GrepQuery {
            pattern: "-x".into(),
            case_sensitive: false,
            whole_word: true,
            regex: false,
            paths: vec!["*.rs".into()],
        };
        let args = query.to_args(false);
        let tail: Vec<&str> = args.iter().map(String::as_str).skip(8).collect();
        assert_eq!(
            tail,
            [
                "--untracked",
                "--exclude-standard",
                "-i",
                "-w",
                "-F",
                "-e",
                "-x",
                "--",
                "*.rs"
            ]
        );
        let bare = GrepQuery {
            case_sensitive: true,
            regex: true,
            ..query
        }
        .to_args(true);
        assert!(!bare.iter().any(|a| a == "--untracked"));
        assert!(bare.ends_with(&[
            "-E".into(),
            "-e".into(),
            "-x".into(),
            "HEAD".into(),
            "--".into(),
            "*.rs".into()
        ]));
    }
}
