#![allow(clippy::unwrap_used)]

//! Who git commits as: told apart from a guess, and set globally. Each test
//! points git at its own empty global config, without the fixture's
//! `GIT_AUTHOR_*` / `GIT_COMMITTER_*`.

use std::path::PathBuf;

use gf_git::GitRunner;
use gf_git::ops::identity::{Identity, identity, set_global_identity};
use gf_test_support::TestRepo;

struct Home {
    _dir: tempfile::TempDir,
    config: PathBuf,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("gitconfig");
        std::fs::write(&config, "").unwrap();
        Self { _dir: dir, config }
    }

    fn runner(&self) -> GitRunner {
        let runner = GitRunner::new().with_cleared_env().with_env([
            ("PATH", std::env::var_os("PATH").unwrap_or_default()),
            ("HOME", self._dir.path().as_os_str().to_owned()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", self.config.clone().into_os_string()),
        ]);
        #[cfg(windows)]
        let runner =
            runner.with_env(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)));
        runner
    }
}

#[tokio::test]
async fn an_identity_git_would_guess_is_not_known() {
    let home = Home::new();
    let repo = TestRepo::new();
    let runner = home.runner();
    assert_eq!(
        identity(&runner, repo.path()).await.unwrap(),
        Identity::default()
    );

    // A name alone is not enough to commit.
    repo.git(&["config", "user.name", "Local Name"]);
    let id = identity(&runner, repo.path()).await.unwrap();
    assert!(!id.known);
    assert_eq!(id.name.as_deref(), Some("Local Name"));

    repo.git(&["config", "user.email", "local@example.com"]);
    let id = identity(&runner, repo.path()).await.unwrap();
    assert!(id.known);
    assert_eq!(id.email.as_deref(), Some("local@example.com"));
}

#[tokio::test]
async fn the_environment_names_the_user_too() {
    let home = Home::new();
    let repo = TestRepo::new();
    let runner = home.runner().with_env([
        ("GIT_AUTHOR_NAME", "Env"),
        ("GIT_AUTHOR_EMAIL", "env@example.com"),
        ("GIT_COMMITTER_NAME", "Env"),
        ("GIT_COMMITTER_EMAIL", "env@example.com"),
    ]);
    let id = identity(&runner, repo.path()).await.unwrap();
    assert!(id.known);
    assert_eq!(id.name, None);
}

#[tokio::test]
async fn a_global_identity_names_the_user_in_every_repository() {
    let home = Home::new();
    let repo = TestRepo::new();
    let runner = home.runner();
    set_global_identity(&runner, "  Ada Lovelace ", "ada@example.com")
        .await
        .unwrap();
    let id = identity(&runner, repo.path()).await.unwrap();
    assert_eq!(
        id,
        Identity {
            known: true,
            name: Some("Ada Lovelace".into()),
            email: Some("ada@example.com".into()),
        }
    );
    let config = std::fs::read_to_string(&home.config).unwrap();
    assert!(config.contains("Ada Lovelace"), "{config}");

    assert!(set_global_identity(&runner, "", "a@b").await.is_err());
    assert!(set_global_identity(&runner, "a\nb", "a@b").await.is_err());
}
