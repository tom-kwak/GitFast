use std::cell::Cell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::backend::redb::Redb;
use crate::backend::{Backend, Row, Tables, TablesMut};
use crate::{Collection, Key, KeyWriter, StoreError};

/// How long a write waits for the one before it.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The database. Cheap to clone, and the clones share it.
#[derive(Clone)]
pub struct Store(Arc<Inner>);

struct Inner {
    path: PathBuf,
    timeout: Duration,
    /// Opened by the first call that needs it.
    backend: Mutex<Option<Arc<dyn Backend>>>,
}

impl Store {
    /// The database in the file at `path`. Touches nothing yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::build(path.into(), TIMEOUT, None)
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self::build(path.into(), timeout, None)
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        let memory = crate::backend::memory::Memory::default();
        Self::build(PathBuf::new(), TIMEOUT, Some(Arc::new(memory)))
    }

    /// A store whose first handle is `backend`; a later one is redb's.
    #[cfg(test)]
    pub(crate) fn with_backend(path: impl Into<PathBuf>, backend: Arc<dyn Backend>) -> Self {
        Self::build(path.into(), TIMEOUT, Some(backend))
    }

    fn build(path: PathBuf, timeout: Duration, backend: Option<Arc<dyn Backend>>) -> Self {
        Self(Arc::new(Inner {
            path,
            timeout,
            backend: Mutex::new(backend),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Runs `f` on the database as it is at one moment.
    pub fn read<R, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&ReadTx<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let backend = self.backend()?;
        let mut f = Some(f);
        let mut result = None;
        let broken = Cell::new(false);
        let run = backend.read(&mut |tables| {
            if let Some(f) = f.take() {
                result = Some(f(&ReadTx {
                    tables,
                    broken: &broken,
                }));
            }
        });
        self.finish(&backend, broken.get(), run, result)
    }

    /// Runs `f` in the one write transaction there is at a time. All it did
    /// is kept when it returns `Ok`, and none of it otherwise.
    pub fn write<R, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&mut WriteTx<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let backend = self.backend()?;
        let mut f = Some(f);
        let mut result = None;
        let broken = Cell::new(false);
        let run = backend.write(self.0.timeout, &mut |tables| {
            let Some(f) = f.take() else {
                return false;
            };
            let done = f(&mut WriteTx {
                tables,
                broken: &broken,
            });
            let commit = done.is_ok();
            result = Some(done);
            commit
        });
        self.finish(&backend, broken.get(), run, result)
    }

    /// What the closure returned, unless the database failed it. A handle
    /// that failed in a way that [`spoils`] it is closed: the next call opens anew.
    /// The closure's error type hides it, so `broken` says when one of its
    /// calls had one.
    fn finish<R, E: From<StoreError>>(
        &self,
        used: &Arc<dyn Backend>,
        broken: bool,
        run: Result<(), StoreError>,
        result: Option<Result<R, E>>,
    ) -> Result<R, E> {
        if broken || matches!(&run, Err(error) if spoils(error)) {
            self.close(used);
        }
        match (run, result) {
            (Err(error), result) => {
                // The closure's own error says more than that of undoing.
                match result {
                    Some(Err(own)) => Err(own),
                    _ => Err(error.into()),
                }
            }
            (Ok(()), Some(result)) => result,
            (Ok(()), None) => Err(StoreError::Other("the transaction did not run".into()).into()),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<dyn Backend>>> {
        self.0
            .backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn backend(&self) -> Result<Arc<dyn Backend>, StoreError> {
        let mut slot = self.slot();
        if let Some(backend) = &*slot {
            return Ok(Arc::clone(backend));
        }
        let backend: Arc<dyn Backend> = Arc::new(Redb::open(&self.0.path, self.0.timeout)?);
        *slot = Some(Arc::clone(&backend));
        Ok(backend)
    }

    fn close(&self, broken: &Arc<dyn Backend>) {
        let mut slot = self.slot();
        if slot.as_ref().is_some_and(|b| Arc::ptr_eq(b, broken)) {
            *slot = None;
        }
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").field("path", &self.0.path).finish()
    }
}

/// The rows of a list: each one read, or why it was not.
pub(crate) type Listed<K, V> = Vec<Result<(K, V), StoreError>>;

/// Whether a handle that gave `error` is of no more use. A damaged file is
/// set aside only where it is opened. A row that cannot be read
/// ([`StoreError::Decode`]) says nothing about the handle.
fn spoils(error: &StoreError) -> bool {
    matches!(error, StoreError::Io(_) | StoreError::Damaged(_))
}

/// Notes such an error of the backend, after which its handle is closed.
fn noted<T>(broken: &Cell<bool>, done: Result<T, StoreError>) -> Result<T, StoreError> {
    if matches!(&done, Err(error) if spoils(error)) {
        broken.set(true);
    }
    done
}

/// Reading, in a transaction of [`Store::read`].
pub struct ReadTx<'a> {
    tables: &'a dyn Tables,
    broken: &'a Cell<bool>,
}

impl ReadTx<'_> {
    pub fn get<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
        key: &K,
    ) -> Result<Option<V>, StoreError> {
        let key = Collection::<K, V>::encode_key(key);
        match noted(self.broken, self.tables.get(&collection.table(), &key))? {
            Some(value) => collection.decode_value(&value).map(Some),
            None => Ok(None),
        }
    }

    /// Every row, in key order.
    pub fn list<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
    ) -> Result<Listed<K, V>, StoreError> {
        self.list_in(collection, &KeyWriter::new())
    }

    /// The rows whose key begins with the parts in `prefix`, in key order.
    pub fn list_in<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
        prefix: &KeyWriter,
    ) -> Result<Listed<K, V>, StoreError> {
        let scanned = self.tables.scan(&collection.table(), prefix.as_bytes());
        let rows: Vec<Row> = noted(self.broken, scanned)?;
        Ok(rows
            .iter()
            .map(|(key, value)| collection.decode_row(key, value))
            .collect())
    }
}

impl fmt::Debug for ReadTx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadTx")
    }
}

/// Reading and writing, in a transaction of [`Store::write`].
pub struct WriteTx<'a> {
    tables: &'a mut dyn TablesMut,
    broken: &'a Cell<bool>,
}

impl WriteTx<'_> {
    /// To read with what reads in either transaction.
    pub fn reading(&self) -> ReadTx<'_> {
        ReadTx {
            tables: &*self.tables,
            broken: self.broken,
        }
    }

    pub fn get<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
        key: &K,
    ) -> Result<Option<V>, StoreError> {
        self.reading().get(collection, key)
    }

    pub fn list<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
    ) -> Result<Listed<K, V>, StoreError> {
        self.reading().list(collection)
    }

    pub fn list_in<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
        prefix: &KeyWriter,
    ) -> Result<Listed<K, V>, StoreError> {
        self.reading().list_in(collection, prefix)
    }

    pub fn put<K: Key, V: Serialize + DeserializeOwned>(
        &mut self,
        collection: &Collection<K, V>,
        key: &K,
        value: &V,
    ) -> Result<(), StoreError> {
        let value = collection.encode_value(value)?;
        let key = Collection::<K, V>::encode_key(key);
        let done = self.tables.put(&collection.table(), &key, &value);
        noted(self.broken, done)
    }

    pub fn remove<K: Key, V: Serialize + DeserializeOwned>(
        &mut self,
        collection: &Collection<K, V>,
        key: &K,
    ) -> Result<(), StoreError> {
        let key = Collection::<K, V>::encode_key(key);
        let done = self.tables.remove(&collection.table(), &key);
        noted(self.broken, done)
    }
}

impl fmt::Debug for WriteTx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WriteTx")
    }
}
