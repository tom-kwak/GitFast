//! Finds out whether a newer gf has been released, and downloads it.
//!
//! Releases live on GitHub under `release-<version>` tags
//! (docs/RELEASING.md). Each one carries a package per platform under a
//! fixed name, with `<name>.sha256` beside it. [`download`] checks the
//! package against that file. Installing the package differs per platform
//! and is the app's job (`gf-app/src/platform/update.rs`): this crate only
//! asks, fetches and verifies.

use std::fmt;
use std::io::Write;
use std::path::Path;

pub use semver;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The GitHub repository gf is released from.
pub const REPO: &str = "tom-kwak/GitFast";

/// What a release tag starts with; the version follows.
const TAG_PREFIX: &str = "release-";

/// The API address that answers with the newest stable release (GitHub
/// leaves pre-releases out of `latest`).
pub fn latest_url() -> String {
    format!("https://api.github.com/repos/{REPO}/releases/latest")
}

/// The web address that redirects to the newest stable release's page
/// (`…/releases/tag/release-0.6.0`). It is not the API, so the API's
/// rate limit (60 an hour per address without a token, often spent on a
/// shared office address) does not apply to it.
pub fn latest_page_url() -> String {
    format!("https://github.com/{REPO}/releases/latest")
}

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// `release-0.6.0`.
    pub tag: String,
    /// The release's page on GitHub.
    pub page: String,
    /// The release notes (Markdown), as published.
    pub notes: String,
}

impl Release {
    /// Where this release's package `asset` downloads from. The address
    /// names the tag, so the file always matches [`Self::version`].
    pub fn asset_url(&self, asset: &str) -> String {
        format!(
            "https://github.com/{REPO}/releases/download/{}/{asset}",
            self.tag
        )
    }

    /// Whether this release is newer than the running `current` version.
    /// A version that does not parse is never older than anything.
    pub fn is_newer_than(&self, current: &str) -> bool {
        Version::parse(current).is_ok_and(|current| self.version > current)
    }

    /// The headings of "What's new" (`### Split terminals`), at most
    /// `most`. Notes without headings give their first bullet points,
    /// with Markdown emphasis removed. The install section the release
    /// workflow appends (`## Install or update`, with `### macOS` …) and
    /// what follows it are not read.
    pub fn highlights(&self, most: usize) -> Vec<String> {
        let notes = || {
            self.notes
                .lines()
                .take_while(|line| !line.trim().starts_with(INSTALL_SECTION))
        };
        let headings: Vec<String> = notes()
            .filter_map(|line| line.trim().strip_prefix("### "))
            .map(plain)
            .filter(|h| !h.is_empty())
            .take(most)
            .collect();
        if !headings.is_empty() {
            return headings;
        }
        notes()
            .filter_map(|line| {
                let line = line.trim_start();
                line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
            })
            .map(plain)
            .filter(|b| !b.is_empty())
            .take(most)
            .collect()
    }
}

/// The heading of the install instructions the release workflow appends
/// to every release (.github/workflows/release.yml).
const INSTALL_SECTION: &str = "## Install or update";

/// `**Split** a \`shell\`` → `Split a shell`.
fn plain(text: &str) -> String {
    text.replace("**", "").replace('`', "").trim().to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No answer that tells: offline, a proxy, rate limits, a server error.
    Unavailable(String),
    /// An answer gf does not understand.
    Invalid(String),
    /// The download is not the file the release published.
    Checksum { expected: String, actual: String },
    /// The download could not be written.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(why) | Self::Invalid(why) | Self::Io(why) => f.write_str(why),
            Self::Checksum { expected, actual } => write!(
                f,
                "the download does not match its checksum (expected {expected}, got {actual})"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// The fields of GitHub's release JSON that gf reads.
#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Reads GitHub's answer for one release.
pub fn parse_release(json: &[u8]) -> Result<Release, Error> {
    let api: ApiRelease = serde_json::from_slice(json)
        .map_err(|e| Error::Invalid(format!("the release answer did not parse: {e}")))?;
    if api.draft || api.prerelease {
        return Err(Error::Invalid(format!(
            "{} is not a published release",
            api.tag_name
        )));
    }
    let version = api
        .tag_name
        .strip_prefix(TAG_PREFIX)
        .and_then(|v| Version::parse(v).ok())
        .ok_or_else(|| Error::Invalid(format!("{} names no version", api.tag_name)))?;
    Ok(Release {
        version,
        tag: api.tag_name,
        page: api.html_url,
        notes: api.body.unwrap_or_default(),
    })
}

/// Asks `url` (normally [`latest_url`]; tests point it at a local server)
/// for the newest release.
pub async fn latest(client: &reqwest::Client, url: &str) -> Result<Release, Error> {
    let response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(unavailable)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Error::Unavailable(format!("GitHub answered {status}")));
    }
    let body = response.bytes().await.map_err(unavailable)?;
    parse_release(&body)
}

/// Reads the release from its page address,
/// `https://github.com/<repo>/releases/tag/release-0.6.0`. The page
/// carries no notes: [`Release::notes`] is empty.
pub fn release_from_page(url: &str) -> Result<Release, Error> {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let tag = url
        .split_once("/releases/tag/")
        .map(|(_, tag)| tag.trim_end_matches('/'))
        .filter(|tag| !tag.is_empty() && !tag.contains('/'))
        .ok_or_else(|| Error::Invalid(format!("{url} is no release page")))?;
    let version = tag
        .strip_prefix(TAG_PREFIX)
        .and_then(|v| Version::parse(v).ok())
        .ok_or_else(|| Error::Invalid(format!("{tag} names no version")))?;
    Ok(Release {
        version,
        tag: tag.to_owned(),
        page: url.to_owned(),
        notes: String::new(),
    })
}

/// Asks `url` (normally [`latest_page_url`]) where it redirects, and reads
/// the release from there.
pub async fn latest_from_page(client: &reqwest::Client, url: &str) -> Result<Release, Error> {
    let response = client.head(url).send().await.map_err(unavailable)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Error::Unavailable(format!("GitHub answered {status}")));
    }
    release_from_page(response.url().as_str())
}

/// Asks the API at `api` for the newest release, notes included. When it
/// gives no answer (a rate limit, a blocked address), asks the release
/// page at `page` instead, which has no notes. When both fail, the API's
/// error is the one returned.
pub async fn newest(client: &reqwest::Client, api: &str, page: &str) -> Result<Release, Error> {
    match latest(client, api).await {
        Err(Error::Unavailable(why)) => latest_from_page(client, page)
            .await
            .map_err(|_| Error::Unavailable(why)),
        other => other,
    }
}

/// The hash in a `.sha256` file (`<hash>  <file name>`, as `sha256sum`
/// writes it), lowercase.
pub fn parse_checksum(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

/// Downloads `url` to `dest` and checks it against `<url>.sha256`, which
/// must exist: a package that cannot be checked is not installed.
/// `progress` hears the bytes so far and the total when the server says.
/// On any failure `dest` is removed.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<(), Error> {
    let result = fetch_checked(client, url, dest, progress).await;
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

async fn fetch_checked(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<(), Error> {
    let sums = get(client, &format!("{url}.sha256")).await?;
    let sums = sums.text().await.map_err(unavailable)?;
    let expected = parse_checksum(&sums)
        .ok_or_else(|| Error::Invalid("the release's checksum file names no hash".into()))?;

    let mut response = get(client, url).await?;
    let total = response.content_length();
    let mut file = std::fs::File::create(dest).map_err(|e| io(dest, &e))?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    progress(done, total);
    while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|e| io(dest, &e))?;
        done += chunk.len() as u64;
        progress(done, total);
    }
    file.sync_all().map_err(|e| io(dest, &e))?;
    let actual = hex(&hasher.finalize());
    if actual != expected {
        return Err(Error::Checksum { expected, actual });
    }
    Ok(())
}

/// A GET that must answer 2xx.
async fn get(client: &reqwest::Client, url: &str) -> Result<reqwest::Response, Error> {
    let response = client.get(url).send().await.map_err(unavailable)?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        Ok(response)
    } else {
        let name = url.rsplit('/').next().unwrap_or(url);
        Err(Error::Unavailable(format!(
            "downloading {name}: the server answered {status}"
        )))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn io(path: &Path, error: &std::io::Error) -> Error {
    Error::Io(format!("{}: {error}", path.display()))
}

/// reqwest's error and its causes, without the URL.
fn unavailable(error: reqwest::Error) -> Error {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    Error::Unavailable(text)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    const NOTES: &str = "## What's new\n\n### Split terminals\n\n- **Split** a shell\n\n\
                         ### A narrow `shell` list\n\n- narrow\n";

    fn release(version: &str, notes: &str) -> Release {
        Release {
            version: Version::parse(version).expect("version"),
            tag: format!("release-{version}"),
            page: String::new(),
            notes: notes.to_owned(),
        }
    }

    #[test]
    fn a_release_tag_gives_its_version() {
        let json = br#"{"tag_name":"release-0.6.0","html_url":"https://x/r","body":"notes","draft":false,"prerelease":false}"#;
        let r = parse_release(json).expect("parses");
        assert_eq!(r.version, Version::new(0, 6, 0));
        assert_eq!(r.tag, "release-0.6.0");
        assert_eq!(r.page, "https://x/r");
        assert_eq!(r.notes, "notes");
        assert_eq!(
            r.asset_url("gf-windows-x64.zip"),
            "https://github.com/tom-kwak/GitFast/releases/download/release-0.6.0/gf-windows-x64.zip"
        );
    }

    #[test]
    fn other_tags_and_unpublished_releases_are_refused() {
        for json in [
            br#"{"tag_name":"v0.6.0","html_url":""}"#.as_slice(),
            br#"{"tag_name":"release-next","html_url":""}"#,
            br#"{"tag_name":"release-0.6.0","html_url":"","prerelease":true}"#,
            br#"{"tag_name":"release-0.6.0","html_url":"","draft":true}"#,
            b"<html>",
        ] {
            assert!(matches!(parse_release(json), Err(Error::Invalid(_))));
        }
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        let r = release("0.6.0", "");
        assert!(r.is_newer_than("0.5.0"));
        assert!(r.is_newer_than("0.6.0-rc.1"), "the release after its rc");
        assert!(!r.is_newer_than("0.6.0"));
        assert!(!r.is_newer_than("0.10.0"));
        assert!(!r.is_newer_than("dev"));
    }

    #[test]
    fn highlights_are_the_headings_or_else_the_first_points() {
        assert_eq!(
            release("0.6.0", NOTES).highlights(8),
            ["Split terminals", "A narrow shell list"]
        );
        assert_eq!(release("0.6.0", NOTES).highlights(1), ["Split terminals"]);
        let points = "Fixes\n\n- **Faster** `status`\n* second\n- third\n";
        assert_eq!(
            release("0.6.1", points).highlights(2),
            ["Faster status", "second"]
        );
        assert!(release("0.6.1", "").highlights(8).is_empty());

        // The install section the release workflow appends is not news.
        let published =
            format!("{NOTES}\n## Install or update\n\n### macOS\n\n- run this\n\n### Windows\n");
        assert_eq!(
            release("0.6.0", &published).highlights(8),
            ["Split terminals", "A narrow shell list"]
        );
        // Generated notes (no headings of their own): their points.
        let generated = "## What's Changed\n* Faster status by @a\n\n\
                         ## Install or update\n\n### macOS\n";
        assert_eq!(
            release("0.6.0", generated).highlights(8),
            ["Faster status by @a"]
        );
    }

    #[test]
    fn a_checksum_file_gives_its_hash() {
        let hash = "AB".repeat(32);
        assert_eq!(
            parse_checksum(&format!("{hash}  gf.zip\n")),
            Some(hash.to_ascii_lowercase())
        );
        assert_eq!(parse_checksum("abc  gf.zip"), None);
        assert_eq!(parse_checksum(""), None);
        assert_eq!(parse_checksum(&"zz".repeat(32)), None);
    }

    /// Serves each response in turn, one per connection, at the returned
    /// origin.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("addr"));
        std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response);
            }
        });
        origin
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    fn sha(body: &[u8]) -> String {
        hex(&Sha256::digest(body))
    }

    #[tokio::test]
    async fn the_latest_release_is_asked_for() {
        let json = br#"{"tag_name":"release-0.6.0","html_url":"p"}"#;
        let origin = serve(vec![ok(json)]);
        let r = latest(&reqwest::Client::new(), &format!("{origin}/latest"))
            .await
            .expect("answers");
        assert_eq!(r.version, Version::new(0, 6, 0));

        let origin = serve(vec![
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ]);
        let err = latest(&reqwest::Client::new(), &format!("{origin}/latest")).await;
        assert_eq!(err, Err(Error::Unavailable("GitHub answered 404".into())));
    }

    #[test]
    fn a_release_page_gives_its_version_and_no_notes() {
        let page = "https://github.com/tom-kwak/GitFast/releases/tag/release-0.6.4";
        let r = release_from_page(page).expect("a release page");
        assert_eq!(r.version, Version::new(0, 6, 4));
        assert_eq!(r.tag, "release-0.6.4");
        assert_eq!(r.page, page);
        assert!(r.notes.is_empty());
        assert!(r.highlights(8).is_empty());

        assert!(release_from_page("https://github.com/tom-kwak/GitFast/releases").is_err());
        assert!(release_from_page("https://github.com/x/y/releases/tag/v1").is_err());
    }

    #[tokio::test]
    async fn a_refused_api_falls_back_to_the_release_page() {
        let refused =
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: /x/releases/tag/release-0.7.0\r\n\
                         Content-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec();
        let origin = serve(vec![refused.clone(), redirect, ok(b"")]);
        let r = newest(
            &reqwest::Client::new(),
            &format!("{origin}/api"),
            &format!("{origin}/x/releases/latest"),
        )
        .await
        .expect("the page answers");
        assert_eq!(r.version, Version::new(0, 7, 0));
        assert!(r.notes.is_empty());

        // Both refused: the API's answer is the one told.
        let origin = serve(vec![refused.clone(), refused]);
        let err = newest(
            &reqwest::Client::new(),
            &format!("{origin}/api"),
            &format!("{origin}/page"),
        )
        .await;
        assert_eq!(err, Err(Error::Unavailable("GitHub answered 403".into())));
    }

    #[tokio::test]
    async fn a_download_that_matches_its_checksum_is_kept() {
        let body = b"the package".to_vec();
        let sums = format!("{}  gf.zip", sha(&body));
        let origin = serve(vec![ok(sums.as_bytes()), ok(&body)]);
        let dir = tempfile::tempdir().expect("dir");
        let dest = dir.path().join("gf.zip");
        let mut heard = Vec::new();
        download(
            &reqwest::Client::new(),
            &format!("{origin}/gf.zip"),
            &dest,
            |done, total| heard.push((done, total)),
        )
        .await
        .expect("downloads");
        assert_eq!(std::fs::read(&dest).expect("kept"), body);
        assert_eq!(heard.first(), Some(&(0, Some(11))));
        assert_eq!(heard.last(), Some(&(11, Some(11))));
    }

    #[tokio::test]
    async fn a_download_that_does_not_match_is_removed() {
        let sums = format!("{}  gf.zip", sha(b"something else"));
        let origin = serve(vec![ok(sums.as_bytes()), ok(b"the package")]);
        let dir = tempfile::tempdir().expect("dir");
        let dest = dir.path().join("gf.zip");
        let err = download(
            &reqwest::Client::new(),
            &format!("{origin}/gf.zip"),
            &dest,
            |_, _| {},
        )
        .await;
        assert!(matches!(err, Err(Error::Checksum { .. })));
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn a_download_without_a_checksum_is_refused() {
        let origin = serve(vec![
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ]);
        let dir = tempfile::tempdir().expect("dir");
        let dest = dir.path().join("gf.zip");
        let err = download(
            &reqwest::Client::new(),
            &format!("{origin}/gf.zip"),
            &dest,
            |_, _| {},
        )
        .await;
        assert_eq!(
            err,
            Err(Error::Unavailable(
                "downloading gf.zip.sha256: the server answered 404".into()
            ))
        );
        assert!(!dest.exists());
    }
}
