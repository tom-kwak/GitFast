mod common;

use common::open;
use gf_git::{CancellationToken, LogOrder, LogQuery, Repository};
use gf_test_support::TestRepo;

async fn find(repo: &Repository, scope: &LogQuery, term: &str) -> Vec<gf_core::model::Commit> {
    repo.search_commits(scope, term, CancellationToken::new())
        .await
        .expect("commit search")
}

#[tokio::test]
async fn finds_literal_message_body_and_hashes_only_in_the_requested_history() {
    let fixture = TestRepo::new();
    fixture.write("file", "root");
    let root = fixture.commit_all("first\n\n한글 Retry.*");
    fixture.git(&["tag", "pinned"]);
    fixture.write("file", "second");
    fixture.commit_all("reTRYx is not a literal match");
    fixture.git(&["switch", "-q", "-c", "topic"]);
    fixture.write("file", "topic");
    let tip = fixture.commit_all(&format!("retry.* on topic ({})", &root[..7]));
    fixture.git(&["switch", "-q", "main"]);
    let repo = open(&fixture).await;
    let all = LogQuery {
        all_refs: true,
        order: LogOrder::Topo,
        ..LogQuery::default()
    };
    let pinned = LogQuery {
        all_refs: false,
        revisions: vec!["refs/tags/pinned".into()],
        ..all.clone()
    };
    let messages = find(&repo, &all, " retry.* ").await;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].id.as_str(), tip);
    assert_eq!(messages[1].id.as_str(), root);
    assert!(messages[1].body.contains("한글"));
    let hash = find(&repo, &all, &root[..7].to_ascii_uppercase()).await;
    assert_eq!(hash.len(), 2);
    assert_eq!(hash[0].id.as_str(), root);
    assert_eq!(hash[1].id.as_str(), tip);
    assert!(find(&repo, &pinned, &tip).await.is_empty());
    let exact = find(&repo, &pinned, &root).await;
    assert_eq!(exact[0].id.as_str(), root);
}

#[tokio::test]
async fn an_unborn_history_is_empty_for_both_search_kinds() {
    let fixture = TestRepo::new();
    let repo = open(&fixture).await;
    for all_refs in [false, true] {
        let query = LogQuery {
            all_refs,
            ..Default::default()
        };
        assert!(
            repo.search_commits(&query, "deadbeef", CancellationToken::new())
                .await
                .expect("empty search")
                .is_empty()
        );
    }
}

#[tokio::test]
async fn a_branchs_own_line_is_searched_as_it_is_listed() {
    let fixture = TestRepo::new();
    fixture.write("file", "root");
    let root = fixture.commit_all("root");
    fixture.git(&["switch", "-q", "-c", "feature"]);
    fixture.write("f", "1");
    let own = fixture.commit_all("needle on feature");
    fixture.git(&["switch", "-q", "main"]);
    fixture.write("file", "main");
    let merged_in = fixture.commit_all("needle on main");
    fixture.git(&["switch", "-q", "feature"]);
    fixture.git(&["merge", "-q", "--no-edit", "main"]);
    let repo = open(&fixture).await;
    let line = LogQuery {
        revisions: vec![format!("{root}..refs/heads/feature")],
        first_parent: true,
        no_merges: true,
        order: LogOrder::Topo,
        ..LogQuery::default()
    };

    let hits = find(&repo, &line, "needle").await;
    let ids: Vec<&str> = hits.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        [own.as_str()],
        "what came in by the merge is not on it"
    );
    let own_id: gf_core::model::Oid = own.parse().expect("oid");
    let in_id: gf_core::model::Oid = merged_in.parse().expect("oid");
    assert_eq!(
        repo.log_position(&line, &own_id).await.expect("position"),
        Some(0)
    );
    assert_eq!(
        repo.log_position(&line, &in_id).await.expect("position"),
        None
    );
}
