//! What gf keeps in its database: the collections, the stored types and how
//! they become the app's (`docs/LOCAL_STORE.md`). Every collection is
//! declared under this module, and named in the test below.
//! [`worktree_order`] is what goes into a repository's git folder instead.

pub(crate) mod agent_limits;
pub(crate) mod agent_sessions;
pub(crate) mod app_state;
pub(crate) mod open_agents;
pub(crate) mod worktree_order;

use std::collections::BTreeMap;

use gf_store::{Collection, Key, KeyError, KeyReader, KeyWriter, ReadTx, StoreError};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The key of a collection that has one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnlyKey;

impl Key for OnlyKey {
    fn write(&self, _: &mut KeyWriter) {}

    fn read(_: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self)
    }
}

/// The row under `key`; one that cannot be read is taken as not there.
fn readable<K: Key, V: Serialize + DeserializeOwned>(
    tx: &ReadTx<'_>,
    collection: &Collection<K, V>,
    key: &K,
) -> Result<Option<V>, StoreError> {
    match tx.get(collection, key) {
        Err(error @ StoreError::Decode { .. }) => {
            tracing::warn!(%error, "a row that cannot be read was left out");
            Ok(None)
        }
        read => read,
    }
}

/// The rows of `collection` that can be read.
fn readable_rows<K: Key + Ord, V: Serialize + DeserializeOwned>(
    tx: &ReadTx<'_>,
    collection: &Collection<K, V>,
) -> Result<BTreeMap<K, V>, StoreError> {
    let rows = tx.list(collection)?;
    let all = rows.len();
    let read: BTreeMap<_, _> = rows.into_iter().filter_map(Result::ok).collect();
    if read.len() < all {
        let rows = all - read.len();
        let collection = collection.name();
        tracing::warn!(rows, collection, "rows that cannot be read were left out");
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_collections_share_a_name() {
        let names = [
            agent_limits::LIMITS.name(),
            agent_sessions::SESSIONS.name(),
            agent_sessions::HIDDEN.name(),
            app_state::LAYOUT.name(),
            app_state::OPEN_TABS.name(),
            app_state::RECENT_REPOS.name(),
            app_state::UPDATE_CHECKS.name(),
            app_state::AGENT_GUIDE.name(),
            app_state::PROJECT_ACCOUNTS.name(),
            app_state::ROLES.name(),
            app_state::DELETED_SAMPLES.name(),
            app_state::LAST_AGENT.name(),
            open_agents::OPEN_AGENTS.name(),
        ];
        let mut unique = names.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }

    #[test]
    fn the_key_of_a_single_row_is_empty_and_works_on_disk() {
        const ONE: Collection<OnlyKey, u64> = Collection::new("one", 1);
        let dir = tempfile::tempdir().expect("dir");
        let store = gf_store::Store::new(dir.path().join("store.redb"));
        store.write(|tx| tx.put(&ONE, &OnlyKey, &7)).expect("write");
        let got = store.read(|tx| tx.get(&ONE, &OnlyKey)).expect("get");
        assert_eq!(got, Some(7));
        let rows = store.read(readable_rows_of_one).expect("list");
        assert_eq!(rows, 1);

        fn readable_rows_of_one(tx: &ReadTx<'_>) -> Result<usize, StoreError> {
            Ok(tx.list(&ONE)?.into_iter().filter_map(Result::ok).count())
        }
    }
}
