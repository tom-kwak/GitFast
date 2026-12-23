//! Provider identity, host selection and token setup.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::Arc;

use crate::http::Connection;
use crate::model::Terms;
use crate::{Hosting, HostingAccount, HostingError};

/// A hosting service with a stable key for per-host overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    GitHub,
    GitLab,
    Other,
}

impl ProviderKind {
    pub const ALL: [Self; 3] = [Self::GitHub, Self::GitLab, Self::Other];

    pub fn key(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Other => "other",
        }
    }
}

/// The provider's requirements for an HTTPS Git credential.
#[derive(Debug)]
pub struct TokenSetup {
    pub page: Option<String>,
    pub guidance: &'static str,
}

/// Provider-specific knowledge used when connecting an account.
pub trait HostingProvider: Debug + Sync {
    fn kind(&self) -> ProviderKind;

    /// Whether the lower-case name without its port suggests this provider.
    fn matches_host(&self, name: &str) -> bool;

    fn token_setup(&self, protocol: &str, host: &str) -> TokenSetup;

    /// How the service names things, before anything is connected; `None`
    /// when gf does not know its API.
    fn terms(&self) -> Option<Terms> {
        None
    }

    /// How to ask the service whose token it is; `None` when it has no
    /// such API.
    fn user_api(&self, _protocol: &str, _host: &str) -> Option<crate::UserApi> {
        None
    }

    /// The account's view of the server.
    ///
    /// # Errors
    ///
    /// [`HostingError::Unsupported`] when gf does not know the service's
    /// API, [`HostingError::Unexpected`] for an address that is none.
    fn account(&self, _connection: Connection) -> Result<Arc<dyn HostingAccount>, HostingError> {
        Err(HostingError::Unsupported("no API for this service".into()))
    }

    /// The project at `path` (`owner/name`). Asks the server nothing yet.
    ///
    /// # Errors
    ///
    /// As [`account`](Self::account), and for a path the service cannot have.
    fn project(
        &self,
        _connection: Connection,
        _path: &str,
    ) -> Result<Arc<dyn Hosting>, HostingError> {
        Err(HostingError::Unsupported("no API for this service".into()))
    }
}

/// The providers registered by the application. Registration order breaks matching ties.
#[derive(Debug)]
pub struct Providers<'a> {
    entries: &'a [&'a dyn HostingProvider],
}

impl<'a> Providers<'a> {
    pub const fn new(entries: &'a [&'a dyn HostingProvider]) -> Self {
        Self { entries }
    }

    pub fn guess(&self, host: &str) -> ProviderKind {
        let name = host.split_once(':').map_or(host, |(name, _)| name);
        let name = name.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|provider| provider.matches_host(&name))
            .map_or(ProviderKind::Other, |provider| provider.kind())
    }

    pub fn for_host(&self, overrides: &BTreeMap<String, String>, host: &str) -> ProviderKind {
        overrides
            .get(host)
            .and_then(|key| ProviderKind::from_key(key))
            .unwrap_or_else(|| self.guess(host))
    }

    pub fn token_setup(
        &self,
        kind: ProviderKind,
        protocol: &str,
        host: &str,
    ) -> Option<TokenSetup> {
        self.entries
            .iter()
            .find(|provider| provider.kind() == kind)
            .map(|provider| provider.token_setup(protocol, host))
    }

    pub fn user_api(
        &self,
        kind: ProviderKind,
        protocol: &str,
        host: &str,
    ) -> Option<crate::UserApi> {
        self.entries
            .iter()
            .find(|provider| provider.kind() == kind)
            .and_then(|provider| provider.user_api(protocol, host))
    }

    /// How the service names things; `None` when gf cannot open its projects.
    pub fn terms(&self, kind: ProviderKind) -> Option<Terms> {
        self.provider(kind).ok()?.terms()
    }

    /// The account's view of its server (see [`HostingProvider::account`]).
    ///
    /// # Errors
    ///
    /// As [`HostingProvider::account`]; also when nothing is registered for
    /// `kind`.
    pub fn account(
        &self,
        kind: ProviderKind,
        connection: Connection,
    ) -> Result<Arc<dyn HostingAccount>, HostingError> {
        self.provider(kind)?.account(connection)
    }

    /// The project at `path` (see [`HostingProvider::project`]).
    ///
    /// # Errors
    ///
    /// As [`HostingProvider::project`]; also when nothing is registered for
    /// `kind`.
    pub fn project(
        &self,
        kind: ProviderKind,
        connection: Connection,
        path: &str,
    ) -> Result<Arc<dyn Hosting>, HostingError> {
        self.provider(kind)?.project(connection, path)
    }

    fn provider(&self, kind: ProviderKind) -> Result<&'a dyn HostingProvider, HostingError> {
        self.entries
            .iter()
            .copied()
            .find(|provider| provider.kind() == kind)
            .ok_or_else(|| HostingError::Unsupported("no API for this service".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeServer;

    #[derive(Debug)]
    struct Plain;

    impl HostingProvider for Plain {
        fn kind(&self) -> ProviderKind {
            ProviderKind::GitLab
        }

        fn matches_host(&self, _: &str) -> bool {
            false
        }

        fn token_setup(&self, _: &str, _: &str) -> TokenSetup {
            TokenSetup {
                page: None,
                guidance: "",
            }
        }

        fn project(&self, _: Connection, path: &str) -> Result<Arc<dyn Hosting>, HostingError> {
            Err(HostingError::Unexpected(format!("asked for {path}")))
        }
    }

    #[test]
    fn a_project_is_opened_by_the_provider_of_its_kind() {
        let providers = Providers::new(&[&Plain]);
        let server = FakeServer::start();
        let open = |kind| {
            providers
                .project(kind, server.connection(), "o/n")
                .expect_err("a stub")
        };
        assert_eq!(
            open(ProviderKind::GitLab),
            HostingError::Unexpected("asked for o/n".into())
        );
        assert!(matches!(
            open(ProviderKind::Other),
            HostingError::Unsupported(_)
        ));
        assert!(matches!(
            providers.account(ProviderKind::GitLab, server.connection()),
            Err(HostingError::Unsupported(_))
        ));
    }
}
