//! The HTTP both services speak: a token header, JSON, `Link` pages and
//! status codes. Providers add paths and payloads.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, LINK, LOCATION, RETRY_AFTER};
use reqwest::{Method, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::model::{Page, PageToken};
use crate::{ApiError, HostingError};

/// The most of a JSON answer that is read.
const MAX_JSON: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// The most characters of an error's reason that are kept.
const MAX_REASON: usize = 1000;
/// A guard for [`Call::all`] against a server whose pages never end.
const MAX_PAGES: usize = 50;

/// A server and the token to use there. The token never shows in `Debug`.
#[derive(Clone)]
pub struct Connection {
    pub client: Client,
    /// `https` or `http`.
    pub protocol: String,
    /// Host name, with `:port` when not the default one.
    pub host: String,
    pub token: String,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("protocol", &self.protocol)
            .field("host", &self.host)
            .field("token", &"…")
            .finish_non_exhaustive()
    }
}

/// An HTTP client that leaves redirects to [`Call`]: reqwest would hand
/// GitLab's `PRIVATE-TOKEN` header on to whatever host a job log is
/// redirected to.
#[derive(Debug, Clone)]
pub struct Client(reqwest::Client);

impl Client {
    /// # Errors
    ///
    /// When the system's TLS cannot be set up.
    pub fn new(user_agent: &str) -> Result<Self, HostingError> {
        reqwest::Client::builder()
            .user_agent(user_agent)
            // Per read, not in all: a long job log may take its time.
            .read_timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map(Self)
            .map_err(unavailable)
    }
}

/// One API of a server: where it is and how it wants the token.
#[derive(Clone)]
pub struct Api {
    client: Client,
    base: Url,
    auth_header: &'static str,
    auth_value: HeaderValue,
    /// Sent with every request (`X-GitHub-Api-Version`).
    headers: &'static [(&'static str, &'static str)],
}

impl fmt::Debug for Api {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Api")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl Api {
    /// `base` is the URL every path is under (`https://host/api/v4`).
    ///
    /// # Errors
    ///
    /// When `base` is not an `http(s)` URL, or the token cannot be sent in a
    /// header (a line break in it).
    pub fn new(
        client: Client,
        base: &str,
        (auth_header, auth_value): (&'static str, String),
        headers: &'static [(&'static str, &'static str)],
    ) -> Result<Self, HostingError> {
        let base = Url::parse(base)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            .ok_or_else(|| HostingError::Unexpected(format!("not a server address: {base}")))?;
        let mut auth_value = HeaderValue::from_str(&auth_value).map_err(|_| {
            HostingError::Unexpected("the token has characters a token cannot have".into())
        })?;
        auth_value.set_sensitive(true);
        Ok(Self {
            client,
            base,
            auth_header,
            auth_value,
            headers,
        })
    }

    /// A request to the path made of `segments`, each escaped whole: a
    /// GitLab project is one segment, slashes and all.
    pub fn call<'a>(
        &self,
        method: Method,
        segments: impl IntoIterator<Item = &'a str>,
    ) -> Call<'_> {
        let mut url = self.base.clone();
        let mut valid = true;
        url.path_segments_mut()
            .expect("Api::new takes only http(s) URLs, which have a path")
            .pop_if_empty()
            .extend(segments.into_iter().inspect(|segment| {
                // Url leaves dots out and an empty one names the list
                // above: either way another endpoint than the one meant.
                valid &= !matches!(*segment, "" | "." | "..");
            }));
        Call {
            api: self,
            method,
            url: if valid {
                Ok(url)
            } else {
                Err(HostingError::Rejected("an empty or dotted name".into()))
            },
            body: None,
            accept: "application/json",
        }
    }

    /// The page a list's [`Page::next`] points at. A token from another
    /// server is refused, so that an answer cannot send the token elsewhere.
    pub fn follow(&self, page: &PageToken) -> Call<'_> {
        let url = Url::parse(page.as_str())
            .ok()
            .filter(|url| url.origin() == self.base.origin())
            .ok_or_else(|| HostingError::Unexpected("a page on another server".into()));
        Call {
            api: self,
            method: Method::GET,
            url,
            body: None,
            accept: "application/json",
        }
    }
}

/// A request being put together.
#[derive(Debug)]
#[must_use = "a call does nothing until it is sent"]
pub struct Call<'a> {
    api: &'a Api,
    method: Method,
    url: Result<Url, HostingError>,
    body: Option<Result<Vec<u8>, HostingError>>,
    accept: &'static str,
}

impl Call<'_> {
    pub fn query(mut self, key: &str, value: impl AsRef<str>) -> Self {
        if let Ok(url) = &mut self.url {
            url.query_pairs_mut().append_pair(key, value.as_ref());
        }
        self
    }

    pub fn json(mut self, body: &impl Serialize) -> Self {
        self.body = Some(
            serde_json::to_vec(body)
                .map_err(|e| HostingError::Unexpected(format!("could not write JSON: {e}"))),
        );
        self
    }

    /// The media type to ask for; JSON unless set.
    pub fn accept(mut self, media_type: &'static str) -> Self {
        self.accept = media_type;
        self
    }

    /// Sends it and drops the body.
    ///
    /// # Errors
    ///
    /// See [`HostingError`]; this goes for every way to send a call.
    pub async fn send(self) -> Result<(), HostingError> {
        self.respond().await.map(drop)
    }

    /// Sends it and reads the JSON answer.
    pub async fn fetch<T: DeserializeOwned>(self) -> Result<T, HostingError> {
        parse(&read(self.respond().await?).await?)
    }

    /// Sends it and reads one page of a list.
    pub async fn page<T: DeserializeOwned>(self) -> Result<Page<T>, HostingError> {
        let response = self.respond().await?;
        let next = next_page(response.url(), response.headers());
        Ok(Page {
            items: parse(&read(response).await?)?,
            next,
        })
    }

    /// Reads every page of a list. Stops with an error past
    /// [`MAX_PAGES`] pages rather than return part of it as the whole.
    pub async fn all<T: DeserializeOwned>(self) -> Result<Vec<T>, HostingError> {
        let api = self.api;
        let mut page = self.page::<T>().await?;
        let mut items = std::mem::take(&mut page.items);
        for _ in 1..MAX_PAGES {
            let Some(next) = page.next.take() else {
                return Ok(items);
            };
            page = api.follow(&next).page().await?;
            items.append(&mut page.items);
        }
        if page.next.is_some() {
            return Err(HostingError::Unexpected(
                "the list has too many pages".into(),
            ));
        }
        Ok(items)
    }

    /// Reads text, keeping only the last `keep` bytes (at a character).
    pub async fn text_tail(self, keep: usize) -> Result<String, HostingError> {
        let mut response = self.respond().await?;
        let mut tail: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            tail.extend_from_slice(&chunk);
            // Cut only now and then: each cut moves the whole tail.
            if tail.len() > keep.saturating_mul(2) {
                tail.drain(..tail.len() - keep);
            }
        }
        let mut start = tail.len().saturating_sub(keep);
        while tail.get(start).is_some_and(|b| b & 0xC0 == 0x80) {
            start += 1;
        }
        Ok(String::from_utf8_lossy(&tail[start..]).into_owned())
    }

    /// Follows redirects, with the token only on the API's own origin.
    async fn respond(self) -> Result<Response, HostingError> {
        let mut url = self.url?;
        let body = self.body.transpose()?;
        let home = self.api.base.origin();
        for _ in 0..=MAX_REDIRECTS {
            let mut request = self
                .api
                .client
                .0
                .request(self.method.clone(), url.clone())
                .header(ACCEPT, self.accept);
            let at_home = url.origin() == home;
            if at_home {
                request = request.header(self.api.auth_header, &self.api.auth_value);
                for (name, value) in self.api.headers {
                    request = request.header(*name, *value);
                }
            }
            if let Some(body) = &body {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(body.clone());
            }
            let response = request.send().await.map_err(unavailable)?;
            let status = response.status();
            if status.is_redirection() {
                url = redirect_target(&self.method, status, &url, response.headers())?;
                continue;
            }
            // Not the token's fault: it was not sent there.
            if !at_home && matches!(status.as_u16(), 401 | 403) {
                return Err(HostingError::Unexpected(format!(
                    "the server redirected to {}, where the token is not sent",
                    url.origin().ascii_serialization()
                )));
            }
            return check(response).await;
        }
        Err(HostingError::Unexpected("too many redirects".into()))
    }
}

/// Where a redirect leads, if it may be followed. A write is sent again
/// only on 307 and 308 of the same server, which say it was not done
/// (GitHub answers so for a renamed repository); after any other it may
/// have been.
fn redirect_target(
    method: &Method,
    status: StatusCode,
    from: &Url,
    headers: &HeaderMap,
) -> Result<Url, HostingError> {
    let refused = |why: &str| Err(HostingError::Unexpected(why.into()));
    let Some(target) = headers
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| from.join(v).ok())
    else {
        return refused("the server redirected to nowhere");
    };
    if from.scheme() == "https" && target.scheme() != "https" {
        return refused("the server redirected to an unencrypted address");
    }
    let repeats = matches!(status.as_u16(), 307 | 308) && target.origin() == from.origin();
    if *method != Method::GET && !repeats {
        return refused("the server redirected the request");
    }
    Ok(target)
}

async fn check(response: Response) -> Result<Response, HostingError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let headers = response.headers().clone();
    let body = read(response).await.unwrap_or_default();
    Err(error_of(status, &headers, &message_of(&body)))
}

/// What a failed status means. GitHub answers a used-up limit with 403 and
/// `x-ratelimit-remaining: 0`, with `retry-after`, or (its secondary limits)
/// with nothing but the message.
fn error_of(status: StatusCode, headers: &HeaderMap, message: &str) -> HostingError {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let retry_after = header(RETRY_AFTER.as_str())
        .and_then(|v| v.parse().ok())
        .map(Duration::from_secs);
    let used_up = header("x-ratelimit-remaining") == Some("0");
    // When the limit starts over, in Unix seconds: GitHub's and GitLab's.
    let until_reset = || {
        let reset = header("x-ratelimit-reset").or_else(|| header("ratelimit-reset"))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Duration::from_secs(reset.parse().ok()?).checked_sub(now)
    };
    let said = |fallback: &str| {
        if message.is_empty() {
            fallback.to_owned()
        } else {
            message.to_owned()
        }
    };
    match status.as_u16() {
        401 => HostingError::Refused,
        429 => HostingError::RateLimited {
            retry_after: retry_after.or_else(until_reset),
        },
        403 if retry_after.is_some()
            || used_up
            || message.to_ascii_lowercase().contains("rate limit") =>
        {
            HostingError::RateLimited {
                retry_after: retry_after.or_else(|| used_up.then(until_reset).flatten()),
            }
        }
        403 => HostingError::Forbidden(said("the server gave no reason")),
        404 => HostingError::NotFound,
        409 => HostingError::Outdated(said("conflict")),
        400..=499 => HostingError::Rejected(said(&format!("the server answered {status}"))),
        _ => HostingError::Unavailable(said(&format!("the server answered {status}"))),
    }
}

/// The reason in an error body: GitHub's `message` and `errors`, GitLab's
/// `message` (a text, a list, or lists by field) or `error`.
fn message_of(body: &[u8]) -> String {
    fn flatten(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) => out.push(text.clone()),
            serde_json::Value::Array(items) => items.iter().for_each(|v| flatten(v, out)),
            serde_json::Value::Object(map) => {
                let text = |key| map.get(key).and_then(serde_json::Value::as_str);
                if let Some(message) = map.get("message") {
                    flatten(message, out);
                } else if let (Some(field), Some(code)) = (text("field"), text("code")) {
                    out.push(format!("{field} {code}"));
                } else {
                    for (field, value) in map {
                        let mut inner = Vec::new();
                        flatten(value, &mut inner);
                        out.extend(inner.into_iter().map(|text| {
                            // GitLab's name for "the whole thing".
                            if field == "base" {
                                text
                            } else {
                                format!("{field} {text}")
                            }
                        }));
                    }
                }
            }
            _ => {}
        }
    }
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(body) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for key in ["message", "error", "error_description", "errors"] {
        if let Some(value) = json.get(key) {
            flatten(value, &mut parts);
        }
    }
    let reason = parts.join("; ");
    match reason.char_indices().nth(MAX_REASON) {
        Some((end, _)) => format!("{}…", &reason[..end]),
        None => reason,
    }
}

/// The `rel="next"` target of the `Link` headers, made absolute. Targets
/// may hold commas and semicolons (a label filter), so they are cut out by
/// their brackets.
fn next_page(from: &Url, headers: &HeaderMap) -> Option<PageToken> {
    headers
        .get_all(LINK)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split('<').skip(1))
        .find_map(|link| {
            let (target, params) = link.split_once('>')?;
            params
                .split([';', ','])
                .filter_map(|param| param.trim().split_once('='))
                .any(|(name, value)| {
                    name.eq_ignore_ascii_case("rel")
                        && value.trim_matches('"').eq_ignore_ascii_case("next")
                })
                .then_some(target)
        })
        .and_then(|target| from.join(target).ok())
        .map(PageToken::new)
}

async fn read(response: Response) -> Result<Vec<u8>, HostingError> {
    read_up_to(response, MAX_JSON).await
}

async fn read_up_to(mut response: Response, limit: usize) -> Result<Vec<u8>, HostingError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
        if body.len() + chunk.len() > limit {
            return Err(HostingError::Unexpected("the answer is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, HostingError> {
    serde_json::from_slice(body).map_err(|e| HostingError::Unexpected(e.to_string()))
}

fn unavailable(error: reqwest::Error) -> HostingError {
    HostingError::Unavailable(crate::api::without_url(error))
}

impl From<ApiError> for HostingError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::Refused => Self::Refused,
            ApiError::Unavailable(why) => Self::Unavailable(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::FakeServer;

    const HEADERS: &[(&str, &str)] = &[("x-version", "1")];

    fn api(server: &FakeServer) -> Api {
        let connection = server.connection();
        Api::new(
            connection.client,
            &format!("http://{}/api", connection.host),
            ("private-token", connection.token),
            HEADERS,
        )
        .expect("an API")
    }

    fn link(server: &FakeServer, target: &str) -> (&'static str, String) {
        let value = format!(
            "<http://{0}/api/first>; rel=\"first\", <http://{0}{target}>; rel=\"next\"",
            server.host()
        );
        ("Link", value)
    }

    #[tokio::test]
    async fn each_segment_and_value_is_escaped_whole() {
        let server = FakeServer::start();
        let target = "/api/projects/g%2Fs%2Fa%20b/x%3Fy%23z%25?q=a%26b+c%2Cd";
        server.on("GET", target, 200, "{}");
        let sent: Result<Value, _> = api(&server)
            .call(Method::GET, ["projects", "g/s/a b", "x?y#z%"])
            .query("q", "a&b c,d")
            .fetch()
            .await;
        assert_eq!(sent, Ok(json!({})), "{:?}", server.requests());
    }

    #[tokio::test]
    async fn a_dotted_or_empty_name_reaches_no_other_endpoint() {
        let server = FakeServer::start();
        for name in ["", ".", ".."] {
            let sent = api(&server)
                .call(Method::DELETE, ["branches", name])
                .send()
                .await;
            assert!(matches!(sent, Err(HostingError::Rejected(_))), "{name:?}");
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn a_request_carries_the_token_the_fixed_headers_and_json() {
        let server = FakeServer::start();
        server.on("POST", "/api/x", 201, "");
        api(&server)
            .call(Method::POST, ["x"])
            .json(&json!({"a": 1}))
            .send()
            .await
            .expect("sent");
        let request = &server.requests()[0];
        assert_eq!(request.header("private-token"), Some("tok"));
        assert_eq!(request.header("x-version"), Some("1"));
        assert_eq!(request.header("accept"), Some("application/json"));
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.json(), json!({"a": 1}));
    }

    #[tokio::test]
    async fn pages_are_followed_to_the_last() {
        let server = FakeServer::start();
        // GitLab repeats a comma in the filter as it is.
        let second = "/api/x?labels=a,b&page=2";
        server.on_with("GET", "/api/x", 200, vec![link(&server, second)], "[1,2]");
        server.on("GET", second, 200, "[3]");
        let api = api(&server);
        let first = api
            .call(Method::GET, ["x"])
            .page::<u8>()
            .await
            .expect("read");
        assert_eq!(first.items, [1, 2]);
        let next = api.follow(&first.next.expect("a next page"));
        let last = next.page::<u8>().await.expect("read");
        assert_eq!((last.items, last.next), (vec![3], None));
        let all = api.call(Method::GET, ["x"]).all::<u8>().await;
        assert_eq!(all, Ok(vec![1, 2, 3]));
    }

    #[tokio::test]
    async fn a_list_without_an_end_is_an_error_not_a_part() {
        let server = FakeServer::start();
        server.on_with("GET", "/api/x", 200, vec![link(&server, "/api/x")], "[1]");
        let all = api(&server).call(Method::GET, ["x"]).all::<u8>().await;
        assert!(matches!(all, Err(HostingError::Unexpected(_))));
        assert_eq!(server.requests().len(), MAX_PAGES);
    }

    #[tokio::test]
    async fn a_next_page_on_another_server_is_not_asked() {
        let (server, other) = (FakeServer::start(), FakeServer::start());
        server.on_with("GET", "/api/x", 200, vec![link(&other, "/api/x")], "[1]");
        let all = api(&server).call(Method::GET, ["x"]).all::<u8>().await;
        assert!(matches!(all, Err(HostingError::Unexpected(_))));
        assert!(other.requests().is_empty());
    }

    #[test]
    fn next_links_are_found_in_every_spelling() {
        let from = Url::parse("https://h/api/x?page=1").expect("url");
        for (value, next) in [
            ("<https://h/a>; rel=\"next\"", Some("https://h/a")),
            (
                "<https://h/p>; rel=\"prev\", </a?l=1,2;3>; rel=next",
                Some("https://h/a?l=1,2;3"),
            ),
            ("<https://h/a>; rel=\"last\"", None),
            ("nonsense", None),
        ] {
            let headers = HeaderMap::from_iter([(LINK, HeaderValue::from_static(value))]);
            let found = next_page(&from, &headers);
            assert_eq!(found.as_ref().map(PageToken::as_str), next, "{value}");
        }
    }

    #[tokio::test]
    async fn a_redirect_elsewhere_goes_without_the_token() {
        let (server, storage) = (FakeServer::start(), FakeServer::start());
        let to = |path: &str| vec![("Location", format!("http://{}{path}", storage.host()))];
        server.on_with("GET", "/api/log", 302, to("/blob?sig=1"), "");
        storage.on("GET", "/blob?sig=1", 200, "the log");
        let log = api(&server).call(Method::GET, ["log"]).text_tail(100).await;
        assert_eq!(log.as_deref(), Ok("the log"));
        let request = &storage.requests()[0];
        assert_eq!(request.header("private-token"), None);
        assert_eq!(request.header("x-version"), None);

        // A refusal there says nothing about the token.
        server.on_with("GET", "/api/moved", 301, to("/private"), "");
        storage.on("GET", "/private", 401, "{}");
        let moved = api(&server).call(Method::GET, ["moved"]).send().await;
        assert!(
            matches!(moved, Err(HostingError::Unexpected(_))),
            "{moved:?}"
        );
    }

    #[tokio::test]
    async fn a_read_follows_its_own_server_with_the_token() {
        let server = FakeServer::start();
        server.on_with(
            "GET",
            "/api/old",
            301,
            vec![("Location", "/api/new".into())],
            "",
        );
        server.on("GET", "/api/new", 200, "7");
        let read = api(&server).call(Method::GET, ["old"]).fetch::<u8>().await;
        assert_eq!(read, Ok(7));
        assert_eq!(server.requests()[1].header("private-token"), Some("tok"));

        server.on_with(
            "GET",
            "/api/loop",
            302,
            vec![("Location", "/api/loop".into())],
            "",
        );
        let looped = api(&server).call(Method::GET, ["loop"]).send().await;
        assert!(matches!(looped, Err(HostingError::Unexpected(_))));
    }

    #[tokio::test]
    async fn a_write_is_repeated_only_when_it_was_surely_not_done() {
        let server = FakeServer::start();
        let to_new = || vec![("Location", "/api/new".to_owned())];
        server.on_with("POST", "/api/done", 302, to_new(), "");
        server.on_with("POST", "/api/renamed", 307, to_new(), "");
        server.on("POST", "/api/new", 200, "{}");
        let post = async |name: &str| {
            let body = json!({"a": 1});
            api(&server)
                .call(Method::POST, [name])
                .json(&body)
                .send()
                .await
        };
        assert!(matches!(
            post("done").await,
            Err(HostingError::Unexpected(_))
        ));
        assert_eq!(server.requests().len(), 1);
        assert_eq!(post("renamed").await, Ok(()));
        assert_eq!(server.requests()[2].json(), json!({"a": 1}));
    }

    #[test]
    fn encryption_is_never_dropped_nor_a_write_handed_on() {
        let from = Url::parse("https://h/api/x").expect("url");
        let follow = |method: Method, status: u16, to: &'static str| {
            let headers = HeaderMap::from_iter([(LOCATION, HeaderValue::from_static(to))]);
            let status = StatusCode::from_u16(status).expect("a status");
            redirect_target(&method, status, &from, &headers).is_ok()
        };
        assert!(follow(Method::GET, 302, "https://other/x"));
        assert!(!follow(Method::GET, 302, "http://h/x"));
        assert!(follow(Method::PUT, 308, "/y"));
        assert!(!follow(Method::PUT, 308, "https://other/x"));
        assert!(!follow(Method::PUT, 303, "/y"));
    }

    #[tokio::test]
    async fn every_failure_says_what_to_do_about_it() {
        use HostingError::*;
        let server = FakeServer::start();
        let limited = |seconds: Option<u64>| RateLimited {
            retry_after: seconds.map(Duration::from_secs),
        };
        let body = r#"{"message":"why"}"#;
        for (i, (status, headers, expected)) in [
            (400, vec![], Rejected("why".into())),
            (401, vec![], Refused),
            (403, vec![], Forbidden("why".into())),
            (403, vec![("x-ratelimit-remaining", "0")], limited(None)),
            (403, vec![("retry-after", "60")], limited(Some(60))),
            (
                403,
                vec![("x-ratelimit-remaining", "9")],
                Forbidden("why".into()),
            ),
            (404, vec![], NotFound),
            (405, vec![], Rejected("why".into())),
            (409, vec![], Outdated("why".into())),
            (422, vec![], Rejected("why".into())),
            (429, vec![("retry-after", "5")], limited(Some(5))),
            (429, vec![], limited(None)),
            (500, vec![], Unavailable("why".into())),
            (503, vec![], Unavailable("why".into())),
        ]
        .into_iter()
        .enumerate()
        {
            let name = i.to_string();
            let headers = headers
                .into_iter()
                .map(|(n, v)| (n, v.to_owned()))
                .collect();
            server.on_with("GET", &format!("/api/{name}"), status, headers, body);
            let got = api(&server).call(Method::GET, [name.as_str()]).send().await;
            assert_eq!(got, Err(expected), "{status}");
        }
        server.on("GET", "/api/html", 502, "<html>Bad gateway</html>");
        let got = api(&server).call(Method::GET, ["html"]).send().await;
        assert!(matches!(got, Err(Unavailable(why)) if why.contains("502")));
    }

    #[test]
    fn a_limit_without_retry_after_waits_for_its_reset() {
        let reset = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after 1970")
            .as_secs()
            + 600;
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        headers.insert("x-ratelimit-reset", HeaderValue::from(reset));
        let HostingError::RateLimited {
            retry_after: Some(wait),
        } = error_of(StatusCode::FORBIDDEN, &headers, "")
        else {
            panic!("a used-up limit with a wait");
        };
        assert!((590..=600).contains(&wait.as_secs()), "{wait:?}");
        let secondary = "You have exceeded a secondary rate limit";
        assert_eq!(
            error_of(StatusCode::FORBIDDEN, &HeaderMap::new(), secondary),
            HostingError::RateLimited { retry_after: None }
        );
    }

    #[test]
    fn both_services_reasons_are_read() {
        for (body, reason) in [
            (
                r#"{"message":"Not Found","documentation_url":"u"}"#,
                "Not Found",
            ),
            (
                r#"{"message":"Validation Failed","errors":[{"resource":"PullRequest","code":"custom","message":"No commits"}]}"#,
                "Validation Failed; No commits",
            ),
            (
                r#"{"message":"Validation Failed","errors":[{"resource":"PullRequest","field":"head","code":"invalid"}]}"#,
                "Validation Failed; head invalid",
            ),
            (r#"{"message":["a","b"]}"#, "a; b"),
            // In both orders at once: sorted, and as sent (serde_json's
            // `preserve_order`, which the app's build turns on).
            (
                r#"{"message":{"base":["no"],"title":["is blank"]}}"#,
                "no; title is blank",
            ),
            (r#"{"error":"title is missing"}"#, "title is missing"),
            (
                r#"{"error":"insufficient_scope","error_description":"needs more","scope":"api"}"#,
                "insufficient_scope; needs more",
            ),
            ("<html>", ""),
            ("[]", ""),
        ] {
            assert_eq!(message_of(body.as_bytes()), reason, "{body}");
        }
        let long = json!({"message": "가".repeat(MAX_REASON + 1)}).to_string();
        assert_eq!(message_of(long.as_bytes()).chars().count(), MAX_REASON + 1);
    }

    #[tokio::test]
    async fn a_log_s_tail_starts_at_a_character() {
        let server = FakeServer::start();
        server.on("GET", "/api/log", 200, "ab가나다");
        server.on("GET", "/api/long", 200, "가".repeat(100_000));
        let api = api(&server);
        for (keep, tail) in [
            (0, ""),
            (3, "다"),
            (4, "다"),
            (5, "다"),
            (6, "나다"),
            (10, "b가나다"),
            (100, "ab가나다"),
        ] {
            let got = api.call(Method::GET, ["log"]).text_tail(keep).await;
            assert_eq!(got.as_deref(), Ok(tail), "{keep}");
        }
        let long = api.call(Method::GET, ["long"]).text_tail(1000).await;
        assert_eq!(long, Ok("가".repeat(333)));
    }

    #[tokio::test]
    async fn an_answer_is_read_up_to_its_limit() {
        let server = FakeServer::start();
        server.on("GET", "/api/x", 200, "12345");
        let read = async |limit| {
            let response = api(&server).call(Method::GET, ["x"]).respond().await?;
            read_up_to(response, limit).await
        };
        assert_eq!(read(5).await.as_deref(), Ok(b"12345".as_slice()));
        assert!(matches!(read(4).await, Err(HostingError::Unexpected(_))));
    }

    #[tokio::test]
    async fn the_token_is_never_shown() {
        let server = FakeServer::start();
        let mut connection = server.connection();
        connection.token = "s3cret".into();
        assert!(!format!("{connection:?}").contains("s3cret"));
        let base = format!("http://{}", connection.host);
        let make = |value: &str| {
            Api::new(
                connection.client.clone(),
                &base,
                ("authorization", value.to_owned()),
                &[],
            )
        };
        let api = make("Bearer s3cret").expect("an API");
        assert!(!format!("{api:?}").contains("s3cret"));
        assert!(!format!("{:?}", api.call(Method::GET, ["x"])).contains("s3cret"));
        let broken = make("s3cret\n").expect_err("no header value");
        assert!(!format!("{broken:?}").contains("s3cret"));
    }

    #[test]
    fn only_web_addresses_are_servers() {
        let client = Client::new("gf-test").expect("a client");
        for base in ["", "github.com", "file:///x", "ssh://h/x"] {
            let api = Api::new(client.clone(), base, ("a", "b".into()), &[]);
            assert!(api.is_err(), "{base}");
        }
    }
}
