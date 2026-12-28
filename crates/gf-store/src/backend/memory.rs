//! A database in memory, to check that the contract does not lean on redb.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::{Backend, Row, Tables, TablesMut, Wrote};
use crate::StoreError;

#[derive(Clone, Default)]
struct Data(BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>>);

impl Tables for Data {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.0.get(table).and_then(|t| t.get(key)).cloned())
    }

    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError> {
        Ok(self
            .0
            .get(table)
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect())
    }
}

impl TablesMut for Data {
    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.0
            .entry(table.to_owned())
            .or_default()
            .insert(key.to_vec(), value.to_vec());
        Ok(())
    }

    fn remove(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        if let Some(table) = self.0.get_mut(table) {
            table.remove(key);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Memory(Mutex<Data>);

impl Backend for Memory {
    fn read(&self, run: &mut dyn FnMut(&dyn Tables)) -> Result<(), StoreError> {
        let data = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        run(&data);
        Ok(())
    }

    fn write(
        &self,
        _timeout: Duration,
        run: &mut dyn FnMut(&mut dyn TablesMut) -> bool,
    ) -> Result<Wrote, StoreError> {
        let mut data = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = data.clone();
        if run(&mut changed) {
            *data = changed;
        }
        Ok(Wrote::Done)
    }
}
