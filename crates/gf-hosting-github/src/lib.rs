//! GitHub (github.com and Enterprise Server) behind the gf-hosting traits.
//!
//! REST wherever it does the job; GraphQL for review threads, draft and
//! auto-merge, which REST lacks.

mod account;
mod changes;
mod checks;
mod graphql;
mod project;
mod reviews;
mod web;
mod wire;

use std::sync::Arc;

use gf_hosting::http::{Api, Connection};
use gf_hosting::model::Terms;
use gf_hosting::{
    Hosting, HostingAccount, HostingError, HostingProvider, ProviderKind, TokenSetup, UserApi,
};

const GITHUB_COM: &str = "github.com";

/// The oldest version of the REST API, which every supported Enterprise
/// Server still speaks.
const HEADERS: &[(&str, &str)] = &[("X-GitHub-Api-Version", "2022-11-28")];

/// Where the REST API is: github.com has its own host for it, Enterprise
/// Server a path.
fn rest_base(protocol: &str, host: &str) -> String {
    if host == GITHUB_COM {
        "https://api.github.com".to_owned()
    } else {
        format!("{protocol}://{host}/api/v3")
    }
}

/// The address `graphql` is under.
fn graphql_base(protocol: &str, host: &str) -> String {
    if host == GITHUB_COM {
        "https://api.github.com".to_owned()
    } else {
        format!("{protocol}://{host}/api")
    }
}

fn api(connection: &Connection, base: &str) -> Result<Api, HostingError> {
    Api::new(
        connection.client.clone(),
        base,
        ("Authorization", format!("Bearer {}", connection.token)),
        HEADERS,
    )
}

fn rest_api(connection: &Connection) -> Result<Api, HostingError> {
    api(
        connection,
        &rest_base(&connection.protocol, &connection.host),
    )
}

fn graphql_api(connection: &Connection) -> Result<Api, HostingError> {
    api(
        connection,
        &graphql_base(&connection.protocol, &connection.host),
    )
}

#[derive(Debug)]
pub struct GitHub;

const TERMS: Terms = Terms {
    change: "pull request",
    short: "PR",
    sigil: '#',
};

impl HostingProvider for GitHub {
    fn kind(&self) -> ProviderKind {
        ProviderKind::GitHub
    }

    fn matches_host(&self, name: &str) -> bool {
        name.contains("github")
    }

    fn token_setup(&self, protocol: &str, host: &str) -> TokenSetup {
        TokenSetup {
            page: Some(format!(
                "{protocol}://{host}/settings/tokens/new?description=gf&scopes=repo,workflow"
            )),
            guidance: "GitHub: use a classic token with the `repo` (and `workflow`) scope.",
        }
    }

    fn terms(&self) -> Option<Terms> {
        Some(TERMS)
    }

    fn user_api(&self, protocol: &str, host: &str) -> Option<UserApi> {
        Some(UserApi {
            url: format!("{}/user", rest_base(protocol, host)),
            auth_header: "Authorization",
            auth_prefix: "Bearer ",
            user_field: "login",
            // Git over HTTPS takes a GitHub token with any user name.
            fills_user: true,
            forbidden_is_valid: false,
            scopes: Some(("x-oauth-scopes", "repo")),
        })
    }

    fn account(&self, connection: Connection) -> Result<Arc<dyn HostingAccount>, HostingError> {
        let rest = rest_api(&connection)?;
        Ok(Arc::new(account::Account { rest }))
    }

    fn project(
        &self,
        connection: Connection,
        path: &str,
    ) -> Result<Arc<dyn Hosting>, HostingError> {
        Ok(Arc::new(project::Project::new(&connection, path)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_com_and_enterprise_servers_have_their_own_user_api() {
        let url = |protocol, host| GitHub.user_api(protocol, host).map(|api| api.url);
        assert_eq!(
            url("https", "github.com").as_deref(),
            Some("https://api.github.com/user")
        );
        assert_eq!(
            url("https", "github.example.com:8443").as_deref(),
            Some("https://github.example.com:8443/api/v3/user")
        );
        assert_eq!(graphql_base("https", GITHUB_COM), "https://api.github.com");
        assert_eq!(
            graphql_base("https", "github.example.com"),
            "https://github.example.com/api"
        );
    }
}
