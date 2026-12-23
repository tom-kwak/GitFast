//! Hosting providers registered by the desktop application.

use gf_hosting::{ApiError, HostingError, Providers, TokenOwner, UserApi};

pub static PROVIDERS: Providers<'static> =
    Providers::new(&[&gf_hosting_github::GitHub, &gf_hosting_gitlab::GitLab]);

/// Asks hosting services whose token it is. Off in tests, which point it
/// at a local server when they need one.
#[derive(Debug, Clone)]
pub struct HostingApi {
    client: Option<reqwest::Client>,
    /// For everything past the token's owner.
    requests: Result<gf_hosting::http::Client, HostingError>,
    /// Sends every request to this origin instead, the path kept (tests).
    origin: Option<String>,
}

impl HostingApi {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("gf/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .ok();
        let requests = gf_hosting::http::Client::new(concat!("gf/", env!("CARGO_PKG_VERSION")));
        Self {
            client,
            requests,
            origin: None,
        }
    }

    /// Asks nothing: every answer is [`ApiError::Unavailable`].
    #[cfg(test)]
    pub fn off() -> Self {
        Self {
            client: None,
            requests: Err(HostingError::Unavailable("no hosting API".into())),
            origin: None,
        }
    }

    /// Asks a local server at `origin` (`http://127.0.0.1:1234`).
    #[cfg(test)]
    pub fn at(origin: impl Into<String>) -> Self {
        Self {
            origin: Some(origin.into()),
            ..Self::new()
        }
    }

    /// What a project is opened with.
    ///
    /// # Errors
    ///
    /// When the system's TLS cannot be set up.
    pub fn requests(&self) -> Result<gf_hosting::http::Client, HostingError> {
        self.requests.clone()
    }

    pub async fn token_owner(&self, api: &UserApi, token: &str) -> Result<TokenOwner, ApiError> {
        let Some(client) = &self.client else {
            return Err(ApiError::Unavailable("no hosting API".into()));
        };
        let url = match &self.origin {
            Some(origin) => format!("{origin}{}", path_of(&api.url)),
            None => api.url.clone(),
        };
        gf_hosting::api::token_owner(client, api, &url, token).await
    }
}

/// `https://host/api/v4/user` → `/api/v4/user`.
fn path_of(url: &str) -> &str {
    url.split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or("/")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gf_hosting::ProviderKind;

    use super::*;

    #[test]
    fn a_redirected_api_keeps_the_path() {
        assert_eq!(path_of("https://api.github.com/user"), "/user");
        assert_eq!(path_of("http://h:8080/api/v4/user"), "/api/v4/user");
        assert_eq!(path_of("https://h"), "/");
    }

    #[test]
    fn registered_providers_detect_cloud_and_custom_hosts() {
        for (host, kind) in [
            ("github.com", ProviderKind::GitHub),
            ("GitHub.example.com", ProviderKind::GitHub),
            ("gitlab.com", ProviderKind::GitLab),
            ("gitlab.local:8080", ProviderKind::GitLab),
            // Not supported yet (PLAN.md §7.2): taken as plain servers.
            ("bitbucket.org", ProviderKind::Other),
            ("codeberg.org", ProviderKind::Other),
            ("dev.azure.com", ProviderKind::Other),
            ("git.example.com", ProviderKind::Other),
            ("git.example.com:8443", ProviderKind::Other),
        ] {
            assert_eq!(PROVIDERS.guess(host), kind, "{host}");
        }
    }

    #[test]
    fn saved_provider_overrides_take_precedence_over_host_detection() {
        let services = BTreeMap::from([
            ("git.example.com".to_owned(), "gitlab".to_owned()),
            ("github.example.com".to_owned(), "gitlab".to_owned()),
            // A service picked before it was taken out falls back to the guess.
            ("gitea.example.com".to_owned(), "gitea".to_owned()),
            ("odd.example.com".to_owned(), "nonsense".to_owned()),
        ]);
        for (host, kind) in [
            ("git.example.com", ProviderKind::GitLab),
            ("github.example.com", ProviderKind::GitLab),
            ("gitea.example.com", ProviderKind::Other),
            ("odd.example.com", ProviderKind::Other),
            ("gitlab.com", ProviderKind::GitLab),
        ] {
            assert_eq!(PROVIDERS.for_host(&services, host), kind, "{host}");
        }
        for kind in ProviderKind::ALL {
            assert_eq!(ProviderKind::from_key(kind.key()), Some(kind));
        }
    }

    #[test]
    fn selection_uses_each_providers_token_policy() {
        let page = |kind, scheme, host| {
            PROVIDERS
                .token_setup(kind, scheme, host)
                .and_then(|setup| setup.page)
        };
        assert_eq!(
            page(ProviderKind::GitLab, "http", "gitlab.local:8080").as_deref(),
            Some(
                "http://gitlab.local:8080/-/user_settings/personal_access_tokens?name=gf&scopes=api,read_repository,write_repository"
            ),
        );
        assert!(
            page(ProviderKind::GitHub, "https", "github.com")
                .is_some_and(|url| url.starts_with("https://github.com/settings/tokens/new"))
        );
        assert!(page(ProviderKind::Other, "https", "git.example.com").is_none());
    }
}
