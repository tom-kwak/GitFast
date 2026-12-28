use std::cell::Cell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::backend::redb::Redb;
use crate::backend::{Backend, Row, Tables, TablesMut, Wrote};
use crate::{Collection, Key, KeyWriter, StoreError};

/// How long a write waits for the one before it.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How often a write looks for the file anew when another gf replaced it.
const WRITE_TRIES: usize = 3;

/// The database. Cheap to clone, and the clones share it.
#[derive(Clone)]
pub struct Store(Arc<Inner>);

struct Inner {
    path: PathBuf,
    timeout: Duration,
    /// Opened by the first call that needs it.
    backend: Mutex<Option<Arc<dyn Backend>>>,
    /// Where a damaged file was moved to, until [`Store::take_set_aside`].
    /// Not under `backend`'s lock, which is held while a file is opened.
    set_aside: Mutex<Option<PathBuf>>,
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
            set_aside: Mutex::default(),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Where a damaged file was moved to since the last call, if one was: a
    /// new, empty database has taken its place. Never blocks on the database.
    pub fn take_set_aside(&self) -> Option<PathBuf> {
        self.set_aside_slot().take()
    }

    /// Runs `f` on the database as it is at one moment.
    pub fn read<R, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&ReadTx<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let backend = self.backend(self.0.timeout)?;
        let mut f = Some(f);
        let mut result = None;
        let harm = Cell::new(Harm::None);
        let run = backend.read(&mut |tables| {
            if let Some(f) = f.take() {
                result = Some(f(&ReadTx {
                    tables,
                    harm: &harm,
                }));
            }
        });
        self.finish(&backend, harm.get(), run, result)
    }

    /// Runs `f` in the one write transaction there is at a time. All it did
    /// is kept when it returns `Ok`, and none of it otherwise.
    pub fn write<R, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&mut WriteTx<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let deadline = Instant::now() + self.0.timeout;
        let left = || deadline.saturating_duration_since(Instant::now());
        let mut f = Some(f);
        let mut result = None;
        let harm = Cell::new(Harm::None);
        for _ in 0..WRITE_TRIES {
            // Opens the file anew after `Stale`.
            let backend = self.backend(left())?;
            let run = backend.write(left(), &mut |tables| {
                let Some(f) = f.take() else {
                    return false;
                };
                let done = f(&mut WriteTx {
                    tables,
                    harm: &harm,
                });
                let commit = done.is_ok();
                result = Some(done);
                commit
            });
            if !matches!(run, Ok(Wrote::Stale)) {
                return self.finish(&backend, harm.get(), run.map(drop), result);
            }
        }
        Err(StoreError::Busy.into())
    }

    /// What the closure returned, unless the database failed it. A handle
    /// that failed is closed, so that the next call opens anew; a damaged file
    /// is moved aside first, as opening it may well succeed. The closure's
    /// error type hides it, so `harm` says when one of its calls had one.
    fn finish<R, E: From<StoreError>>(
        &self,
        used: &Arc<dyn Backend>,
        harm: Harm,
        run: Result<(), StoreError>,
        result: Option<Result<R, E>>,
    ) -> Result<R, E> {
        let harm = harm.max(run.as_ref().err().map_or(Harm::None, Harm::of));
        if harm == Harm::File {
            match used.set_aside(self.0.timeout) {
                Ok(Some(aside)) => *self.set_aside_slot() = Some(aside),
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "damaged store not set aside"),
            }
        }
        if harm > Harm::None {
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

    fn backend(&self, timeout: Duration) -> Result<Arc<dyn Backend>, StoreError> {
        let mut slot = self.slot();
        // Another gf may have moved the file aside and made a new one.
        if let Some(backend) = &*slot
            && backend.is_current()
        {
            return Ok(Arc::clone(backend));
        }
        *slot = None;
        let (redb, aside) = Redb::open(&self.0.path, timeout)?;
        if aside.is_some() {
            *self.set_aside_slot() = aside;
        }
        let backend: Arc<dyn Backend> = Arc::new(redb);
        *slot = Some(Arc::clone(&backend));
        Ok(backend)
    }

    fn set_aside_slot(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.0
            .set_aside
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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

/// What an error of the backend says about its handle and its file. A row
/// that cannot be read ([`StoreError::Decode`]) says nothing about either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Harm {
    None,
    /// The handle is of no more use.
    Handle,
    /// Nor is the file: it is moved aside.
    File,
}

impl Harm {
    fn of(error: &StoreError) -> Self {
        match error {
            StoreError::Io(_) => Self::Handle,
            StoreError::Damaged(_) => Self::File,
            _ => Self::None,
        }
    }
}

/// Notes the harm of such an error.
fn noted<T>(harm: &Cell<Harm>, done: Result<T, StoreError>) -> Result<T, StoreError> {
    if let Err(error) = &done {
        harm.set(harm.get().max(Harm::of(error)));
    }
    done
}

/// Reading, in a transaction of [`Store::read`].
pub struct ReadTx<'a> {
    tables: &'a dyn Tables,
    harm: &'a Cell<Harm>,
}

impl ReadTx<'_> {
    pub fn get<K: Key, V: Serialize + DeserializeOwned>(
        &self,
        collection: &Collection<K, V>,
        key: &K,
    ) -> Result<Option<V>, StoreError> {
        let key = Collection::<K, V>::encode_key(key);
        match noted(self.harm, self.tables.get(&collection.table(), &key))? {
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
        let rows: Vec<Row> = noted(self.harm, scanned)?;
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
    harm: &'a Cell<Harm>,
}

impl WriteTx<'_> {
    /// To read with what reads in either transaction.
    pub fn reading(&self) -> ReadTx<'_> {
        ReadTx {
            tables: &*self.tables,
            harm: self.harm,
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
        noted(self.harm, done)
    }

    pub fn remove<K: Key, V: Serialize + DeserializeOwned>(
        &mut self,
        collection: &Collection<K, V>,
        key: &K,
    ) -> Result<(), StoreError> {
        let key = Collection::<K, V>::encode_key(key);
        let done = self.tables.remove(&collection.table(), &key);
        noted(self.harm, done)
    }
}

impl fmt::Debug for WriteTx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WriteTx")
    }
}
