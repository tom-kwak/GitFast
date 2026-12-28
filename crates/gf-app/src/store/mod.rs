//! What gf keeps in its database: the collections, the stored types and how
//! they become the app's (`docs/LOCAL_STORE.md`). Every collection is
//! declared under this module, and named in the test below.

pub(crate) mod agent_sessions;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_collections_share_a_name() {
        let names = [
            agent_sessions::SESSIONS.name(),
            agent_sessions::HIDDEN.name(),
        ];
        let mut unique = names.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }
}
