//! Addresses of GitLab's own pages.

use gf_hosting::HostingError;
use gf_hosting::model::WebTarget;
use url::Url;

/// Where a project's pages are.
#[derive(Debug)]
pub struct WebPages {
    project: Url,
}

impl WebPages {
    /// `server` is `https://host`, `path` the project's.
    pub fn new(server: &str, path: &str) -> Result<Self, HostingError> {
        let mut project = Url::parse(server)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(|| HostingError::Unexpected(format!("not a server address: {server}")))?;
        extend(&mut project, path.split('/'));
        Ok(Self { project })
    }

    pub fn url(&self, target: &WebTarget) -> String {
        let mut url = self.project.clone();
        match target {
            WebTarget::Project => {}
            WebTarget::Branch(branch) => {
                extend(&mut url, ["-", "tree"].into_iter().chain(branch.split('/')));
            }
            WebTarget::Commit(sha) => extend(&mut url, ["-", "commit", sha]),
            WebTarget::File {
                revision,
                path,
                lines,
            } => {
                extend(
                    &mut url,
                    ["-", "blob"]
                        .into_iter()
                        .chain(revision.split('/'))
                        .chain(path.split('/')),
                );
                let anchor = lines.map(|(first, last)| {
                    if first == last {
                        format!("L{first}")
                    } else {
                        format!("L{first}-{last}")
                    }
                });
                url.set_fragment(anchor.as_deref());
            }
            WebTarget::Change(number) => {
                extend(&mut url, ["-", "merge_requests", &number.to_string()]);
            }
            WebTarget::NewChange { head, base } => {
                extend(&mut url, ["-", "merge_requests", "new"]);
                let mut query = url.query_pairs_mut();
                query.append_pair("merge_request[source_branch]", head);
                if let Some(base) = base {
                    query.append_pair("merge_request[target_branch]", base);
                }
            }
        }
        url.into()
    }
}

/// Adds path segments, each escaped.
fn extend<'a>(url: &mut Url, segments: impl IntoIterator<Item = &'a str>) {
    url.path_segments_mut()
        .expect("WebPages::new takes only http(s) URLs, which have a path")
        .pop_if_empty()
        .extend(segments);
}
