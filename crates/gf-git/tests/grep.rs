mod common;

use std::path::Path;

use common::open;
use gf_core::GfError;
use gf_git::{CancellationToken, GREP_LIMIT, GrepQuery, GrepResult, Repository};
use gf_test_support::TestRepo;

async fn grep(repo: &Repository, query: GrepQuery) -> GrepResult {
    repo.grep(&query, CancellationToken::new(), None)
        .await
        .expect("grep")
}

fn text(pattern: &str) -> GrepQuery {
    GrepQuery {
        pattern: pattern.into(),
        ..GrepQuery::default()
    }
}

fn places(result: &GrepResult) -> Vec<(String, u32, u32)> {
    result
        .matches
        .iter()
        .map(|m| (m.path.to_string_lossy().into_owned(), m.line, m.column))
        .collect()
}

#[tokio::test]
async fn searches_tracked_and_untracked_files_but_not_ignored_or_binary_ones() {
    let fixture = TestRepo::new();
    fixture.write(".gitignore", "build/\n");
    fixture.write("src/a.rs", "fn main() {\n    Needle();\n}\n");
    fixture.write("한글 폴더/b.txt", "needle\r\n");
    fixture.commit_all("init");
    fixture.write("new.txt", "a NEEDLE\n");
    fixture.write("build/out.txt", "needle\n");
    std::fs::write(fixture.path().join("blob.bin"), b"needle\0\x01").expect("write blob");
    let repo = open(&fixture).await;

    let result = grep(&repo, text("needle")).await;
    assert!(!result.truncated);
    assert_eq!(
        places(&result),
        [
            ("new.txt".into(), 1, 3),
            ("src/a.rs".into(), 2, 5),
            ("한글 폴더/b.txt".into(), 1, 1),
        ]
    );
    assert_eq!(result.matches[1].text, "    Needle();");
    assert_eq!(result.matches[2].text, "needle", "no CR");
}

#[tokio::test]
async fn case_word_regex_and_paths_narrow_the_search() {
    let fixture = TestRepo::new();
    fixture.write("a.rs", "Needle\nneedles\nneedle.x\n");
    fixture.write("docs/b.md", "needle\n");
    fixture.commit_all("init");
    let repo = open(&fixture).await;
    let lines = |r: &GrepResult| -> Vec<u32> { r.matches.iter().map(|m| m.line).collect() };

    let case = grep(
        &repo,
        GrepQuery {
            case_sensitive: true,
            paths: vec!["*.rs".into()],
            ..text("Needle")
        },
    )
    .await;
    assert_eq!(lines(&case), [1]);

    let word = grep(
        &repo,
        GrepQuery {
            whole_word: true,
            paths: vec!["*.rs".into()],
            ..text("needle")
        },
    )
    .await;
    assert_eq!(lines(&word), [1, 3], "not `needles`");

    // `.` is any character only as a regex.
    let literal = grep(&repo, text("d.e")).await;
    assert!(literal.matches.is_empty());
    let regex = grep(
        &repo,
        GrepQuery {
            regex: true,
            ..text("dle.x$")
        },
    )
    .await;
    assert_eq!(places(&regex), [("a.rs".into(), 3, 4)]);

    let excluded = grep(
        &repo,
        GrepQuery {
            paths: vec![":!docs/".into()],
            ..text("needle")
        },
    )
    .await;
    assert!(
        excluded
            .matches
            .iter()
            .all(|m| m.path.as_path() == Path::new("a.rs"))
    );
}

#[tokio::test]
async fn no_match_is_empty_and_a_broken_pattern_says_why() {
    let fixture = TestRepo::new();
    fixture.write("a.txt", "x\n");
    fixture.commit_all("init");
    let repo = open(&fixture).await;
    assert_eq!(grep(&repo, text("absent")).await, GrepResult::default());
    let broken = repo
        .grep(
            &GrepQuery {
                regex: true,
                ..text("(")
            },
            CancellationToken::new(),
            None,
        )
        .await;
    match broken {
        // git's wording differs by build ("parentheses not balanced",
        // "Unmatched ( or \\(" on Windows): it names the pattern.
        Err(GfError::Other(why)) => assert!(why.contains('('), "{why}"),
        other => panic!("expected git's reason, got {other:?}"),
    }
}

/// A folder git cannot read makes it warn; with no match that is still
/// "nothing found", not an error.
#[cfg(unix)]
#[tokio::test]
async fn a_warning_with_no_match_is_still_no_match() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = TestRepo::new();
    fixture.write("a.txt", "x\n");
    fixture.commit_all("init");
    fixture.write("locked/b.txt", "y\n");
    let locked = fixture.path().join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let repo = open(&fixture).await;
    let result = repo
        .grep(&text("absent"), CancellationToken::new(), None)
        .await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(result.expect("no match"), GrepResult::default());
}

#[tokio::test]
async fn stops_at_the_limit_and_cuts_long_lines() {
    let fixture = TestRepo::new();
    let many = "hit\n".repeat(GREP_LIMIT + 50);
    fixture.write("many.txt", &many);
    fixture.write("wide.min.js", &format!("{}hit\n", "x".repeat(100_000)));
    fixture.commit_all("init");
    let repo = open(&fixture).await;

    let result = grep(&repo, text("hit")).await;
    assert!(result.truncated);
    assert_eq!(result.matches.len(), GREP_LIMIT);

    let wide = grep(
        &repo,
        GrepQuery {
            paths: vec!["*.js".into()],
            ..text("hit")
        },
    )
    .await;
    assert_eq!(wide.matches.len(), 1);
    assert_eq!(wide.matches[0].column, 100_001);
    assert!(wide.matches[0].text.len() <= gf_git::GREP_LINE_BYTES);
}

#[tokio::test]
async fn a_bare_repository_searches_its_head_tree() {
    let source = TestRepo::new();
    source.write("src/lib.rs", "pub fn needle() {}\n");
    source.commit_all("init");
    let bare = TestRepo::new_bare();
    source.git(&["push", "-q", &bare.path().to_string_lossy(), "main"]);
    let repo = open(&bare).await;
    let result = grep(&repo, text("needle")).await;
    assert_eq!(places(&result), [("src/lib.rs".into(), 1, 8)]);

    let empty = TestRepo::new_bare();
    let repo = open(&empty).await;
    assert_eq!(grep(&repo, text("needle")).await, GrepResult::default());
}

#[tokio::test]
async fn a_cancelled_search_stops() {
    let fixture = TestRepo::new();
    fixture.write("a.txt", "x\n");
    fixture.commit_all("init");
    let repo = open(&fixture).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = repo.grep(&text("x"), cancel, None).await;
    assert!(matches!(result, Err(GfError::Cancelled)), "{result:?}");
}

#[tokio::test]
async fn searched_files_are_the_files_grep_looks_in() {
    let fixture = TestRepo::new();
    fixture.write(".gitignore", "build/\n");
    fixture.write("src/needle.rs", "x\n");
    fixture.write("docs/b.md", "y\n");
    fixture.commit_all("init");
    fixture.write("new.txt", "z\n");
    fixture.write("build/out.txt", "ignored\n");
    let repo = open(&fixture).await;
    let names = |list: gf_git::FileList| -> Vec<String> {
        assert!(!list.truncated);
        list.files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    };
    let all = repo
        .searched_files(&[], CancellationToken::new())
        .await
        .expect("list");
    assert_eq!(
        names(all),
        [".gitignore", "docs/b.md", "new.txt", "src/needle.rs"]
    );
    let masked = repo
        .searched_files(&["*.rs".into()], CancellationToken::new())
        .await
        .expect("list");
    assert_eq!(names(masked), ["src/needle.rs"]);

    let bare = TestRepo::new_bare();
    fixture.git(&["push", "-q", &bare.path().to_string_lossy(), "main"]);
    let repo = open(&bare).await;
    let files = repo
        .searched_files(&[], CancellationToken::new())
        .await
        .expect("list");
    assert_eq!(names(files), [".gitignore", "docs/b.md", "src/needle.rs"]);
    // Masks work as in grep: globs and excludes (ls-tree takes neither).
    let masked = repo
        .searched_files(&["*.rs".into(), ":!docs/".into()], CancellationToken::new())
        .await
        .expect("list");
    assert_eq!(names(masked), ["src/needle.rs"]);
    let none = repo
        .searched_files(&["*.none".into()], CancellationToken::new())
        .await
        .expect("no file is no error");
    assert!(none.files.is_empty());
    let empty = TestRepo::new_bare();
    let repo = open(&empty).await;
    assert!(
        repo.searched_files(&[], CancellationToken::new())
            .await
            .expect("list")
            .files
            .is_empty()
    );
}

#[tokio::test]
async fn matches_come_while_git_still_searches_and_add_up_to_the_result() {
    let fixture = TestRepo::new();
    for file in 0..5 {
        fixture.write(format!("f{file}.txt"), &"a needle here\n".repeat(500));
    }
    fixture.commit_all("init");
    let repo = open(&fixture).await;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let result = repo
        .grep(&text("needle"), CancellationToken::new(), Some(sender))
        .await
        .expect("grep");
    let mut parts = Vec::new();
    while let Ok(batch) = batches.try_recv() {
        parts.push(batch);
    }
    assert!(parts.len() > 1, "in parts");
    assert_eq!(parts.concat(), result.matches);
    assert!(result.truncated);
    assert_eq!(result.matches.len(), GREP_LIMIT);
}
