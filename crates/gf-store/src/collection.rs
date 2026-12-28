use std::fmt;
use std::marker::PhantomData;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Key, KeyError, KeyReader, KeyWriter, StoreError};

/// A named set of rows, declared once as a `const`.
pub struct Collection<K, V> {
    name: &'static str,
    version: u32,
    types: PhantomData<fn() -> (K, V)>,
}

impl<K, V> Collection<K, V> {
    pub const fn new(name: &'static str, version: u32) -> Self {
        Self {
            name,
            version,
            types: PhantomData,
        }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// `name@version`.
    pub fn table(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }
}

impl<K: Key, V: Serialize + DeserializeOwned> Collection<K, V> {
    pub(crate) fn encode_key(key: &K) -> Vec<u8> {
        let mut w = KeyWriter::new();
        key.write(&mut w);
        w.as_bytes().to_vec()
    }

    pub(crate) fn encode_value(&self, value: &V) -> Result<Vec<u8>, StoreError> {
        serde_json::to_vec(value)
            .map_err(|e| StoreError::Other(format!("a row of {} not written: {e}", self.name)))
    }

    pub(crate) fn decode_value(&self, bytes: &[u8]) -> Result<V, StoreError> {
        serde_json::from_slice(bytes).map_err(|e| self.unreadable(e.to_string()))
    }

    pub(crate) fn decode_row(&self, key: &[u8], value: &[u8]) -> Result<(K, V), StoreError> {
        let mut r = KeyReader::new(key);
        let key = K::read(&mut r).map_err(|e| self.unreadable(e.to_string()))?;
        if !r.finished() {
            return Err(self.unreadable(KeyError.to_string()));
        }
        Ok((key, self.decode_value(value)?))
    }

    fn unreadable(&self, message: String) -> StoreError {
        StoreError::Decode {
            collection: self.name,
            message,
        }
    }
}

impl<K, V> fmt::Debug for Collection<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Collection({}@{})", self.name, self.version)
    }
}
