//! Hosting account support for GitHub.

use gf_hosting::{HostingProvider, ProviderKind, TokenSetup, UserApi};

#[derive(Debug)]
pub struct GitHub;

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

    fn user_api(&self, protocol: &str, host: &str) -> Option<UserApi> {
        // github.com answers on its own API host; Enterprise Server under /api/v3.
        let url = if host == "github.com" {
            "https://api.github.com/user".to_owned()
        } else {
            format!("{protocol}://{host}/api/v3/user")
        };
        Some(UserApi {
            url,
            auth_header: "Authorization",
            auth_prefix: "Bearer ",
            user_field: "login",
            // Git over HTTPS takes a GitHub token with any user name.
            fills_user: true,
            forbidden_is_valid: false,
            scopes: Some(("x-oauth-scopes", "repo")),
        })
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
    }
}
