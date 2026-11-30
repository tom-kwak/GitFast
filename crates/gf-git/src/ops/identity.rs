//! Who git records as a commit's author and committer (`user.name`,
//! `user.email`), and setting it for every repository of this user.
//!
//! Without one, git either refuses to commit ("Please tell me who you
//! are") or makes up `you@host.local`. gf asks before the first commit
//! instead of after it fails.

use std::path::Path;

use gf_core::{GfError, Result};

use crate::cli::{GitCommand, GitRunner};

/// What git knows of the user in a repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Identity {
    /// git can name the author and the committer without guessing: from
    /// `user.name`/`user.email` in any config, or `GIT_AUTHOR_*` /
    /// `GIT_COMMITTER_*` in the environment.
    pub known: bool,
    /// `user.name` as configured, if it is (to start the setup from).
    pub name: Option<String>,
    /// `user.email` as configured, if it is.
    pub email: Option<String>,
}

/// What git knows of the user in the repository at `cwd`. Reads config
/// and the environment only; nothing is written.
pub async fn identity(runner: &GitRunner, cwd: &Path) -> Result<Identity> {
    // `user.useConfigOnly` stops git from guessing (login name, host):
    // `git var` then fails unless the identity is really set.
    let ident = |var: &'static str| {
        GitCommand::new(["-c", "user.useConfigOnly=true", "var", var])
            .current_dir(cwd)
            .read_only()
            .allow_failure()
    };
    let (author, committer) = (ident("GIT_AUTHOR_IDENT"), ident("GIT_COMMITTER_IDENT"));
    let (author, committer, name, email) = tokio::join!(
        runner.run(&author),
        runner.run(&committer),
        config_value(runner, cwd, "user.name"),
        config_value(runner, cwd, "user.email"),
    );
    Ok(Identity {
        known: author?.success() && committer?.success(),
        name: name?,
        email: email?,
    })
}

/// `key`'s value in the repository at `cwd` (any scope); `None` when unset.
async fn config_value(runner: &GitRunner, cwd: &Path, key: &str) -> Result<Option<String>> {
    let out = runner
        .run(
            &GitCommand::new(["config", "--get", key])
                .current_dir(cwd)
                .read_only()
                .allow_failure(),
        )
        .await?;
    // Exit code 1: not set. Anything else non-zero is a real error.
    match out.exit_code {
        Some(0) => {
            let value = out.stdout_str().trim().to_owned();
            Ok((!value.is_empty()).then_some(value))
        }
        Some(1) => Ok(None),
        code => Err(GfError::GitCommand {
            argv: vec!["config".into(), "--get".into(), key.into()],
            exit_code: code,
            stderr: out.stderr.trim().to_owned(),
        }),
    }
}

/// Sets `user.name` and `user.email` for every repository of this user
/// (`git config --global`). A repository's own values still win in it.
pub async fn set_global_identity(runner: &GitRunner, name: &str, email: &str) -> Result<()> {
    let name = name.trim();
    let email = email.trim();
    if name.is_empty() || email.is_empty() {
        return Err(GfError::Other("both a name and an email are needed".into()));
    }
    if [name, email].iter().any(|v| v.contains(['\n', '\r'])) {
        return Err(GfError::Other("a name or email cannot span lines".into()));
    }
    // Run outside any repository, as for the other global settings.
    let global = |key: &str, value: &str| {
        GitCommand::new(["config", "--global", key, value]).current_dir(std::env::temp_dir())
    };
    runner.run(&global("user.name", name)).await?;
    runner.run(&global("user.email", email)).await?;
    Ok(())
}
