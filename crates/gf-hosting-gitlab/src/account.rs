//! A GitLab server seen by one account.

use gf_hosting::http::Api;
use gf_hosting::model::{Page, PageToken, Repository, User};
use gf_hosting::{HostingAccount, HostingError, Reply};
use reqwest::Method;

use crate::reply;
use crate::wire::{WireProject, WireUser};

#[derive(Debug)]
pub struct Account {
    api: Api,
}

impl Account {
    pub fn new(api: Api) -> Self {
        Self { api }
    }

    async fn list_repositories(
        &self,
        search: Option<&str>,
        page: Option<&PageToken>,
    ) -> Result<Page<Repository>, HostingError> {
        let call = match page {
            Some(page) => self.api.follow(page),
            None => {
                let call = self
                    .api
                    .call(Method::GET, ["projects"])
                    .query("membership", "true")
                    .query("archived", "false")
                    .query("order_by", "last_activity_at")
                    .query("sort", "desc")
                    .query("per_page", "50");
                match search.map(str::trim).filter(|text| !text.is_empty()) {
                    // With the namespaces, `group/name` finds something too.
                    Some(text) => call
                        .query("search", text)
                        .query("search_namespaces", "true"),
                    None => call,
                }
            }
        };
        let page = call.page::<WireProject>().await?;
        Ok(Page {
            items: page.items.into_iter().map(Repository::from).collect(),
            next: page.next,
        })
    }
}

impl HostingAccount for Account {
    fn me(&self) -> Reply<'_, User> {
        reply(async move {
            let user: WireUser = self.api.call(Method::GET, ["user"]).fetch().await?;
            Ok(user.into())
        })
    }

    fn repositories<'a>(
        &'a self,
        search: Option<&'a str>,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<Repository>> {
        reply(self.list_repositories(search, page))
    }
}
