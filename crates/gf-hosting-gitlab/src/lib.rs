//! Hosting account support for GitLab.

use gf_hosting::{HostingProvider, ProviderKind, TokenSetup, UserApi};

#[derive(Debug)]
pub struct GitLab;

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
                "{protocol}://{host}/-/user_settings/personal_access_tokens?name=gf&scopes=read_repository,write_repository"
            )),
            guidance: "GitLab: use a token with `read_repository` and `write_repository`.",
        }
    }

    fn user_api(&self, protocol: &str, host: &str) -> Option<UserApi> {
        Some(UserApi {
            url: format!("{protocol}://{host}/api/v4/user"),
            auth_header: "PRIVATE-TOKEN",
            auth_prefix: "",
            user_field: "username",
            fills_user: false,
            // A token scoped to repositories only may not read its user.
            forbidden_is_valid: true,
            scopes: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_self_hosted_gitlab_answers_on_its_own_host() {
        let api = GitLab.user_api("http", "gitlab.local:8080").expect("api");
        assert_eq!(api.url, "http://gitlab.local:8080/api/v4/user");
        assert!(api.forbidden_is_valid);
    }
}
