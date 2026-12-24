//! Addresses on GitHub's website.

use gf_hosting::model::WebTarget;
use reqwest::Url;

pub(crate) fn url(base: &Url, owner: &str, name: &str, target: &WebTarget) -> String {
    let mut url = base.clone();
    let mut line_range = None;
    {
        let mut path = url
            .path_segments_mut()
            .expect("Project::new parsed an http(s) URL, which has a path");
        path.pop_if_empty().push(owner).push(name);
        match target {
            WebTarget::Project => {}
            WebTarget::Branch(branch) => {
                path.push("tree").extend(branch.split('/'));
            }
            WebTarget::Commit(sha) => {
                path.push("commit").push(sha);
            }
            WebTarget::File {
                revision,
                path: file,
                lines,
            } => {
                path.push("blob")
                    .extend(revision.split('/'))
                    .extend(file.split('/'));
                line_range = *lines;
            }
            WebTarget::Change(number) => {
                path.push("pull").push(&number.to_string());
            }
            WebTarget::NewChange { head, base } => {
                let range = match base {
                    Some(base) => format!("{base}...{head}"),
                    None => head.clone(),
                };
                path.push("compare").extend(range.split('/'));
            }
        }
    }
    if matches!(target, WebTarget::NewChange { .. }) {
        url.set_query(Some("expand=1"));
    }
    if let Some((first, last)) = line_range {
        // Markdown is shown rendered, without lines, unless asked plain.
        url.set_query(Some("plain=1"));
        url.set_fragment(Some(&if first == last {
            format!("L{first}")
        } else {
            format!("L{first}-L{last}")
        }));
    }
    url.into()
}

#[cfg(test)]
mod tests {
    use gf_hosting::model::ChangeNumber;

    use super::*;

    #[test]
    fn every_page_is_addressed_with_its_parts_escaped() {
        let base = Url::parse("https://github.com").expect("url");
        for (target, path) in [
            (WebTarget::Project, ""),
            (
                WebTarget::Branch("feature/a#b?".into()),
                "/tree/feature/a%23b%3F",
            ),
            (WebTarget::Commit("abc".into()), "/commit/abc"),
            (
                WebTarget::File {
                    revision: "main".into(),
                    path: "src/한 글%.md".into(),
                    lines: Some((3, 7)),
                },
                "/blob/main/src/%ED%95%9C%20%EA%B8%80%25.md?plain=1#L3-L7",
            ),
            (WebTarget::Change(ChangeNumber(12)), "/pull/12"),
            (
                WebTarget::NewChange {
                    head: "feature/x".into(),
                    base: Some("main".into()),
                },
                "/compare/main...feature/x?expand=1",
            ),
            (
                WebTarget::NewChange {
                    head: "x".into(),
                    base: None,
                },
                "/compare/x?expand=1",
            ),
        ] {
            assert_eq!(
                url(&base, "o", "r", &target),
                format!("https://github.com/o/r{path}")
            );
        }
    }
}
