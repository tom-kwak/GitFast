//! A repository `octocat/Hello-World` on a fake Enterprise Server.
#![allow(dead_code)] // Each test file uses its own part.

use std::sync::Arc;

use gf_hosting::testing::{FakeServer, Request};
use gf_hosting::{Hosting, HostingProvider};
use gf_hosting_github::GitHub;
use serde_json::{Value, json};

pub const REPO: &str = "/api/v3/repos/octocat/Hello-World";
pub const GRAPHQL: &str = "/api/graphql";
pub const HEAD: &str = "6dcb09b5b57875f334f61aebed695e2e4193db5e";

pub fn project(server: &FakeServer) -> Arc<dyn Hosting> {
    GitHub
        .project(server.connection(), "octocat/Hello-World")
        .expect("a project")
}

pub fn at(path: &str) -> String {
    format!("{REPO}{path}")
}

pub fn repo(full_name: &str) -> Value {
    json!({
        "full_name": full_name,
        "private": false,
        "visibility": "public",
        "description": "This your first repo!",
        "default_branch": "master",
        "clone_url": format!("https://github.com/{full_name}.git"),
        "ssh_url": format!("git@github.com:{full_name}.git"),
        "html_url": format!("https://github.com/{full_name}"),
        "archived": false,
    })
}

/// The example of `GET /repos/{owner}/{repo}/pulls/{pull_number}`, cut to
/// what matters.
pub fn pull() -> Value {
    json!({
        "node_id": "PR_1",
        "html_url": "https://github.com/octocat/Hello-World/pull/1347",
        "number": 1347,
        "state": "open",
        "title": "Amazing new feature",
        "user": {"login": "octocat", "id": 1},
        "body": "Please pull these awesome changes in!",
        "labels": [{"name": "bug", "color": "f29513"}],
        "milestone": {"number": 1, "title": "v1.0"},
        "updated_at": "2011-01-26T19:01:12Z",
        "merged_at": null,
        "assignees": [{"login": "hubot"}],
        "requested_reviewers": [{"login": "other_user"}],
        "requested_teams": [],
        "head": {"ref": "new/topic", "sha": HEAD, "repo": repo("octocat/Hello-World")},
        "base": {"ref": "master", "sha": "abc", "repo": repo("octocat/Hello-World")},
        "draft": false,
        "auto_merge": null,
        "mergeable": true,
        "mergeable_state": "clean",
    })
}

pub fn with(mut value: Value, fields: Value) -> Value {
    for (key, field) in fields.as_object().expect("an object") {
        value[key] = field.clone();
    }
    value
}

/// `METHOD path` of every request, without the common prefix.
pub fn calls(server: &FakeServer) -> Vec<String> {
    server
        .requests()
        .iter()
        .map(|r| format!("{} {}", r.method, r.target.trim_start_matches(REPO)))
        .collect()
}

pub fn last(server: &FakeServer) -> Request {
    server.requests().pop().expect("a request")
}
