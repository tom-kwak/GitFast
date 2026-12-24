//! What a GitHub account sees without a repository.

use gf_hosting::http::Api;
use gf_hosting::model::{Page, PageToken, Repository, User};
use gf_hosting::{HostingAccount, HostingError, Reply};
use reqwest::Method;

use crate::project::PER_PAGE;
use crate::wire;

/// How many pages one search looks through before it hands back what it has.
const SEARCHED_PAGES: usize = 5;

#[derive(Debug)]
pub(crate) struct Account {
    pub(crate) rest: Api,
}

impl Account {
    /// GitHub's repository search cannot be held to what the account may
    /// clone, so names are matched here. A page without a match can still
    /// have a next one.
    async fn list(
        &self,
        search: Option<&str>,
        page: Option<&PageToken>,
    ) -> Result<Page<Repository>, HostingError> {
        let search = search.unwrap_or_default().trim().to_lowercase();
        let mut call = match page {
            Some(page) => self.rest.follow(page),
            None => self
                .rest
                .call(Method::GET, ["user", "repos"])
                .query("sort", "pushed")
                .query("direction", "desc")
                .query("per_page", PER_PAGE),
        };
        let mut looked = 1;
        loop {
            let page: Page<wire::Repo> = call.page().await?;
            let items: Vec<Repository> = page
                .items
                .into_iter()
                .filter(|repo| repo.full_name.to_lowercase().contains(&search))
                .map(Into::into)
                .collect();
            match page.next {
                Some(next) if items.is_empty() && looked < SEARCHED_PAGES => {
                    looked += 1;
                    call = self.rest.follow(&next);
                }
                next => return Ok(Page { items, next }),
            }
        }
    }
}

impl HostingAccount for Account {
    fn me(&self) -> Reply<'_, User> {
        Box::pin(async {
            let user: wire::User = self.rest.call(Method::GET, ["user"]).fetch().await?;
            Ok(user.into())
        })
    }

    fn repositories<'a>(
        &'a self,
        search: Option<&'a str>,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<Repository>> {
        Box::pin(self.list(search, page))
    }
}
