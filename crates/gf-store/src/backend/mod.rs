//! What a database has to do for [`crate::Store`]: ordered tables of bytes,
//! and transactions over them.

#[cfg(test)]
pub(crate) mod memory;
pub(crate) mod redb;

use std::time::Duration;

use crate::StoreError;

pub(crate) type Row = (Vec<u8>, Vec<u8>);

/// A table that was never written is empty.
pub(crate) trait Tables {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError>;
    /// The rows whose key starts with `prefix`, in key order.
    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError>;
}

pub(crate) trait TablesMut: Tables {
    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError>;
    fn remove(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError>;
}

pub(crate) trait Backend: Send + Sync {
    fn read(&self, run: &mut dyn FnMut(&dyn Tables)) -> Result<(), StoreError>;

    /// One write at a time, among all who share the database: waits `timeout`
    /// for it, then is [`StoreError::Busy`]. `run` returns whether to commit.
    fn write(
        &self,
        timeout: Duration,
        run: &mut dyn FnMut(&mut dyn TablesMut) -> bool,
    ) -> Result<(), StoreError>;
}
