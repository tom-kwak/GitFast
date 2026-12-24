//! GitLab behind the gf-hosting contract, over its REST API v4.
//!
//! GitLab.com and self-managed servers answer alike; what an older server
//! lacks is told by [`gf_hosting::Hosting::support`].

mod account;
mod actions;
mod changes;
mod checks;
mod merging;
mod project;
mod reviews;
#[cfg(test)]
mod tests;
mod web;
mod wire;

use std::sync::Arc;

use gf_hosting::http::{Api, Connection};
use gf_hosting::model::Terms;
use gf_hosting::{
    Hosting, HostingAccount, HostingError, HostingProvider, ProviderKind, Reply, TokenSetup,
    UserApi,
};

use crate::account::Account;
use crate::project::Project;

const AUTH_HEADER: &str = "PRIVATE-TOKEN";

#[derive(Debug)]
pub struct GitLab;

const TERMS: Terms = Terms {
    change: "merge request",
    short: "MR",
    sigil: '!',
};

impl HostingProvider for GitLab {
    fn kind(&self) -> ProviderKind {
        ProviderKind::GitLab
    }

    fn matches_host(&self, name: &str) -> bool {
        name.contains("gitlab")
    }

    fn token_setup(&self, protocol: &str, host: &str) -> TokenSetup {
        TokenSetup {
            page: Some(format!(
                "{protocol}://{host}/-/user_settings/personal_access_tokens?name=gf&scopes=api,read_repository,write_repository"
            )),
            guidance: "GitLab: use a token with `read_repository` and `write_repository`; merge requests also need `api`.",
        }
    }

    fn terms(&self) -> Option<Terms> {
        Some(TERMS)
    }

    fn user_api(&self, protocol: &str, host: &str) -> Option<UserApi> {
        Some(UserApi {
            url: format!("{protocol}://{host}/api/v4/user"),
            auth_header: AUTH_HEADER,
            auth_prefix: "",
            user_field: "username",
            fills_user: false,
            // A token scoped to repositories only may not read its user.
            forbidden_is_valid: true,
            scopes: None,
        })
    }

    fn account(&self, connection: Connection) -> Result<Arc<dyn HostingAccount>, HostingError> {
        Ok(Arc::new(Account::new(api(connection)?)))
    }

    fn project(
        &self,
        connection: Connection,
        path: &str,
    ) -> Result<Arc<dyn Hosting>, HostingError> {
        let server = format!("{}://{}", connection.protocol, connection.host);
        Ok(Arc::new(Project::new(api(connection)?, &server, path)?))
    }
}

fn api(connection: Connection) -> Result<Api, HostingError> {
    let base = format!("{}://{}/api/v4", connection.protocol, connection.host);
    Api::new(
        connection.client,
        &base,
        (AUTH_HEADER, connection.token),
        &[],
    )
}

/// Boxes an answer, with GitLab's terse errors put in words.
fn reply<'a, T>(answer: impl Future<Output = Result<T, HostingError>> + Send + 'a) -> Reply<'a, T> {
    Box::pin(async move { answer.await.map_err(explain) })
}

/// A token made for Git alone gets `insufficient_scope` from the API.
fn explain(error: HostingError) -> HostingError {
    match error {
        HostingError::Forbidden(why) if why.contains("insufficient_scope") => {
            HostingError::Forbidden(
                "this token works for Git only; merge requests need one with the `api` scope"
                    .into(),
            )
        }
        other => other,
    }
}

/// GitLab answers 409 for more than a moved head: a second merge request for
/// a branch, no auto-merge to cancel, a busy server. Only merging and
/// approving with a `sha` mean [`HostingError::Outdated`]; every other call
/// that can get one goes through here.
fn not_outdated(error: HostingError) -> HostingError {
    match error {
        HostingError::Outdated(why) => HostingError::Rejected(why),
        other => other,
    }
}

/// GitLab answers 401 both for a bad token and for "you may not do this".
/// Use after a request the token passed: then it is the latter.
fn not_allowed(what: &'static str) -> impl FnOnce(HostingError) -> HostingError {
    move |error| match error {
        HostingError::Refused => HostingError::Forbidden(format!("this account may not {what}")),
        other => other,
    }
}
