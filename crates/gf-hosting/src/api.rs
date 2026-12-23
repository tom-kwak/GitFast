//! Asks a hosting service whose token it is: verifies a token without a
//! repository to read, and fills in the user name it belongs to.

use std::fmt;

/// How to ask a service who a token belongs to (see
/// [`crate::HostingProvider::user_api`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserApi {
    /// The endpoint answering with the token's user, as JSON.
    pub url: String,
    /// The header carrying the token, and what goes before the token.
    pub auth_header: &'static str,
    pub auth_prefix: &'static str,
    /// The JSON field with the user name.
    pub user_field: &'static str,
    /// Git takes the token with any user name, so the dialog may leave it
    /// empty and gf fills in the one the service names.
    pub fills_user: bool,
    /// A 403 answers a valid token that may not read the user (a token
    /// scoped to repositories only).
    pub forbidden_is_valid: bool,
    /// The response header listing a classic token's scopes, and the one
    /// Git over HTTPS needs.
    pub scopes: Option<(&'static str, &'static str)>,
}

/// Whose token it is, as the service said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenOwner {
    /// `None`: the token is valid but may not read its user.
    pub user: Option<String>,
    /// A scope the token lacks for Git (only told for classic tokens).
    pub missing_scope: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// The service refused the token (401).
    Refused,
    /// No answer that tells: offline, a proxy, an old server, rate limits.
    Unavailable(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused => f.write_str("the token was refused"),
            Self::Unavailable(why) => f.write_str(why),
        }
    }
}

/// Asks `api` (at `url`, which tests point at a local server) whose
/// `token` it is.
pub async fn token_owner(
    client: &reqwest::Client,
    api: &UserApi,
    url: &str,
    token: &str,
) -> Result<TokenOwner, ApiError> {
    let response = client
        .get(url)
        .header(api.auth_header, format!("{}{token}", api.auth_prefix))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::Unavailable(without_url(e)))?;
    let status = response.status().as_u16();
    let scopes = api.scopes.and_then(|(header, _)| {
        response
            .headers()
            .get(header)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });
    match status {
        200..=299 => {}
        401 => return Err(ApiError::Refused),
        403 if api.forbidden_is_valid => {
            return Ok(TokenOwner {
                user: None,
                missing_scope: None,
            });
        }
        _ => {
            return Err(ApiError::Unavailable(format!(
                "the server answered {status}"
            )));
        }
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| ApiError::Unavailable(without_url(e)))?;
    let user = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|json| json.get(api.user_field)?.as_str().map(str::to_owned))
        .filter(|user| !user.is_empty())
        .ok_or_else(|| ApiError::Unavailable("the answer named no user".into()))?;
    Ok(TokenOwner {
        user: Some(user),
        missing_scope: missing_scope(api, scopes.as_deref()),
    })
}

/// The scope a classic token lacks, from its scopes header; nothing for
/// tokens without one (fine-grained tokens list none).
fn missing_scope(api: &UserApi, listed: Option<&str>) -> Option<&'static str> {
    let (_, needed) = api.scopes?;
    let listed = listed?;
    (!listed.split(',').any(|scope| scope.trim() == needed)).then_some(needed)
}

/// reqwest's error without the URL (said elsewhere) or its query.
pub(crate) fn without_url(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    fn api(scopes: bool) -> UserApi {
        UserApi {
            url: String::new(),
            auth_header: "Authorization",
            auth_prefix: "Bearer ",
            user_field: "login",
            fills_user: true,
            forbidden_is_valid: false,
            scopes: scopes.then_some(("x-oauth-scopes", "repo")),
        }
    }

    /// Answers one request with `response` and returns its URL.
    fn serve_once(response: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/user", listener.local_addr().expect("addr"));
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(response.as_bytes());
        });
        url
    }

    async fn ask(api: &UserApi, response: &'static str) -> Result<TokenOwner, ApiError> {
        let url = serve_once(response);
        token_owner(&reqwest::Client::new(), api, &url, "tok").await
    }

    #[tokio::test]
    async fn the_service_names_the_token_s_user() {
        let owner = ask(
            &api(true),
            "HTTP/1.1 200 OK\r\nx-oauth-scopes: repo, workflow\r\nContent-Length: 16\r\n\
             Connection: close\r\n\r\n{\"login\":\"octo\"}",
        )
        .await;
        assert_eq!(
            owner,
            Ok(TokenOwner {
                user: Some("octo".into()),
                missing_scope: None
            })
        );
    }

    #[tokio::test]
    async fn a_refused_or_unclear_answer_says_so() {
        let refused = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert_eq!(ask(&api(false), refused).await, Err(ApiError::Refused));
        let forbidden = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert!(matches!(
            ask(&api(false), forbidden).await,
            Err(ApiError::Unavailable(_))
        ));
        let scoped = UserApi {
            forbidden_is_valid: true,
            ..api(false)
        };
        assert_eq!(
            ask(&scoped, forbidden).await,
            Ok(TokenOwner {
                user: None,
                missing_scope: None
            })
        );
        let no_user = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        assert!(matches!(
            ask(&api(false), no_user).await,
            Err(ApiError::Unavailable(_))
        ));
    }

    #[test]
    fn only_a_classic_token_s_scopes_can_lack_one() {
        let api = api(true);
        assert_eq!(missing_scope(&api, Some("repo, workflow")), None);
        assert_eq!(missing_scope(&api, Some("read:user")), Some("repo"));
        assert_eq!(missing_scope(&api, Some("")), Some("repo"));
        assert_eq!(missing_scope(&api, None), None, "fine-grained");
    }
}
