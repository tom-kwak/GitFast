//! The local database every gf of this user shares: typed collections of
//! JSON values under fixed binary keys. The rules are in
//! `docs/LOCAL_STORE.md`.
//!
//! Every call blocks, so none belongs on a UI thread.

mod backend;
mod collection;
mod error;
mod key;
mod store;
#[cfg(test)]
mod tests;

pub use collection::Collection;
pub use error::StoreError;
pub use key::{Key, KeyError, KeyReader, KeyWriter};
pub use store::{ReadTx, Store, WriteTx};
