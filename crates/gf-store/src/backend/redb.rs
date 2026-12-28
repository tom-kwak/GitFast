//! redb, shared between processes. The only code that knows it.

use std::cell::Cell;
use std::fs::{File, TryLockError};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ::redb::{
    Builder, ConcurrencyMode, Database, DatabaseError, ReadTransaction, ReadableDatabase,
    ReadableTable, StorageError, TableDefinition, TableError, TransactionError, WriteTransaction,
};
use same_file::Handle;

use super::{Backend, Row, Tables, TablesMut, Wrote};
use crate::StoreError;

/// redb's own default is 1 GiB.
const CACHE_SIZE: usize = 8 << 20;
/// Between two looks at a lock someone else holds.
const RETRY: Duration = Duration::from_millis(10);

fn definition(name: &str) -> TableDefinition<'_, &'static [u8], &'static [u8]> {
    TableDefinition::new(name)
}

thread_local! {
    /// A panic is on its way out of a call into redb.
    static REDB_PANICKED: Cell<bool> = const { Cell::new(false) };
}

/// Makes a call into redb, marking a panic that comes out of it.
fn in_redb<T>(call: impl FnOnce() -> T) -> T {
    struct Mark;
    impl Drop for Mark {
        fn drop(&mut self) {
            if thread::panicking() {
                REDB_PANICKED.set(true);
            }
        }
    }
    let _mark = Mark;
    call()
}

/// Runs a whole transaction. redb panics on some damaged pages, which this
/// makes [`StoreError::Damaged`]; any other panic is gf's own and goes on.
/// Caught out here, so that the transaction is dropped while unwinding, where
/// redb knows not to touch what the panic left.
fn guarded(transaction: impl FnOnce() -> Result<(), StoreError>) -> Result<(), StoreError> {
    REDB_PANICKED.set(false);
    panic::catch_unwind(AssertUnwindSafe(transaction)).unwrap_or_else(|payload| {
        if REDB_PANICKED.replace(false) {
            Err(StoreError::Damaged(
                "a part of it cannot be read".to_owned(),
            ))
        } else {
            panic::resume_unwind(payload)
        }
    })
}

pub(crate) struct Redb {
    database: Database,
    path: PathBuf,
    /// The file `database` is in.
    file: Handle,
    /// `store.lock`, which every gf holds to open the database and to write
    /// to it: redb's open waits without end for another process's write, so
    /// no open may meet one. Every version of gf has to keep to this.
    lock: PathBuf,
}

impl Redb {
    /// Opens the database at `path`, making one if there is none. A damaged
    /// one is moved aside first, to the path returned with it. One gf at a
    /// time, as two that find the same damaged file would otherwise move away
    /// each other's new one.
    pub(crate) fn open(
        path: &Path,
        timeout: Duration,
    ) -> Result<(Self, Option<PathBuf>), StoreError> {
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(dir)?;
        let lock_path = path.with_extension("lock");
        // Released with the handle.
        let _lock = lock(&lock_path, Instant::now() + timeout)?;
        create_private(dir, path)?;
        let mut moved = None;
        let database = match open_file(path) {
            Err(Failed::Damaged(why)) => {
                let aside = set_aside(path)?;
                tracing::warn!(%why, aside = %aside.display(), "damaged store set aside");
                moved = Some(aside);
                create_private(dir, path)?;
                open_file(path).map_err(Failed::into_error)
            }
            opened => opened.map_err(Failed::into_error),
        }?;
        let redb = Self {
            database,
            path: path.to_path_buf(),
            file: Handle::from_path(path)?,
            lock: lock_path,
        };
        Ok((redb, moved))
    }
}

fn lock(path: &Path, deadline: Instant) -> Result<File, StoreError> {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(RETRY),
            Err(TryLockError::WouldBlock) => return Err(StoreError::Busy),
            Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
                return Ok(file);
            }
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

/// An empty file only the user can read (`tempfile` makes it so), which redb
/// takes as a new database.
fn create_private(dir: &Path, path: &Path) -> Result<(), StoreError> {
    if path.try_exists()? {
        return Ok(());
    }
    match tempfile::NamedTempFile::new_in(dir)?.persist_noclobber(path) {
        Err(e) if e.error.kind() != io::ErrorKind::AlreadyExists => Err(e.error.into()),
        _ => Ok(()),
    }
}

enum Failed {
    /// Not a database any more: to be moved aside.
    Damaged(String),
    /// May be fine: stays where it is.
    Other(StoreError),
}

impl Failed {
    fn into_error(self) -> StoreError {
        match self {
            Self::Damaged(why) => StoreError::Damaged(why),
            Self::Other(error) => error,
        }
    }
}

fn open_file(path: &Path) -> Result<Database, Failed> {
    // redb may panic on a corrupted file.
    let opened = panic::catch_unwind(AssertUnwindSafe(|| {
        Builder::new()
            .set_cache_size(CACHE_SIZE)
            .set_concurrency_mode(ConcurrencyMode::MultiWriter)
            .create(path)
    }));
    match opened {
        Ok(Ok(database)) => Ok(database),
        Ok(Err(DatabaseError::Storage(StorageError::Corrupted(why)))) => Err(Failed::Damaged(why)),
        // "magic number mismatch": some other file. Or one that ends inside
        // its header; redb reads that under its locks, so no writer makes it
        // look so for a moment.
        Ok(Err(DatabaseError::Storage(StorageError::Io(e))))
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            Err(Failed::Damaged(e.to_string()))
        }
        Ok(Err(e)) => Err(Failed::Other(database_error(e))),
        Err(_) => Err(Failed::Damaged("opening it failed".to_owned())),
    }
}

fn set_aside(path: &Path) -> io::Result<std::path::PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let aside = path.with_extension(format!("unreadable-{now}.redb"));
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

fn database_error(error: DatabaseError) -> StoreError {
    match error {
        DatabaseError::Storage(e) => storage_error(e),
        e @ (DatabaseError::DatabaseAlreadyOpen
        | DatabaseError::LockProtocolMismatch
        | DatabaseError::UpgradeRequired(_)) => StoreError::Unavailable(e.to_string()),
        e => StoreError::Other(e.to_string()),
    }
}

fn storage_error(error: StorageError) -> StoreError {
    match error {
        StorageError::Io(e) => e.into(),
        // The handle is of no more use, as after the error itself.
        e @ StorageError::PreviousIo => io::Error::other(e.to_string()).into(),
        StorageError::Corrupted(why) => StoreError::Damaged(why),
        e => StoreError::Other(e.to_string()),
    }
}

fn table_error(error: TableError) -> StoreError {
    match error {
        TableError::Storage(e) => storage_error(e),
        e => StoreError::Other(e.to_string()),
    }
}

fn transaction_error(error: TransactionError) -> StoreError {
    match error {
        TransactionError::Storage(e) => storage_error(e),
        TransactionError::WouldBlock => StoreError::Busy,
        e => StoreError::Other(e.to_string()),
    }
}

fn get_in(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, StoreError> {
    let value = table.get(key).map_err(storage_error)?;
    Ok(value.map(|v| v.value().to_vec()))
}

fn scan_in(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
) -> Result<Vec<Row>, StoreError> {
    let mut rows = Vec::new();
    for row in table.range(prefix..).map_err(storage_error)? {
        let (key, value) = row.map_err(storage_error)?;
        if !key.value().starts_with(prefix) {
            break;
        }
        rows.push((key.value().to_vec(), value.value().to_vec()));
    }
    Ok(rows)
}

impl Tables for ReadTransaction {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        in_redb(|| match self.open_table(definition(table)) {
            Ok(table) => get_in(&table, key),
            Err(TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(table_error(e)),
        })
    }

    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError> {
        in_redb(|| match self.open_table(definition(table)) {
            Ok(table) => scan_in(&table, prefix),
            Err(TableError::TableDoesNotExist(_)) => Ok(Vec::new()),
            Err(e) => Err(table_error(e)),
        })
    }
}

// Opening a table in a write transaction makes it.
impl Tables for WriteTransaction {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        in_redb(|| {
            get_in(
                &self.open_table(definition(table)).map_err(table_error)?,
                key,
            )
        })
    }

    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError> {
        in_redb(|| {
            scan_in(
                &self.open_table(definition(table)).map_err(table_error)?,
                prefix,
            )
        })
    }
}

impl TablesMut for WriteTransaction {
    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        in_redb(|| {
            let mut table = self.open_table(definition(table)).map_err(table_error)?;
            table.insert(key, value).map_err(storage_error)?;
            Ok(())
        })
    }

    fn remove(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        in_redb(|| {
            let mut table = self.open_table(definition(table)).map_err(table_error)?;
            table.remove(key).map_err(storage_error)?;
            Ok(())
        })
    }
}

impl Backend for Redb {
    fn is_current(&self) -> bool {
        Handle::from_path(&self.path).is_ok_and(|now| now == self.file)
    }

    fn set_aside(&self, timeout: Duration) -> Result<Option<PathBuf>, StoreError> {
        let _lock = lock(&self.lock, Instant::now() + timeout)?;
        // Another gf may have moved it already, and made a new one there.
        if !self.is_current() {
            return Ok(None);
        }
        let aside = set_aside(&self.path)?;
        tracing::warn!(aside = %aside.display(), "damaged store set aside");
        Ok(Some(aside))
    }

    fn read(&self, run: &mut dyn FnMut(&dyn Tables)) -> Result<(), StoreError> {
        guarded(|| {
            let transaction = in_redb(|| self.database.begin_read()).map_err(transaction_error)?;
            run(&transaction);
            Ok(())
        })
    }

    fn write(
        &self,
        timeout: Duration,
        run: &mut dyn FnMut(&mut dyn TablesMut) -> bool,
    ) -> Result<Wrote, StoreError> {
        let deadline = Instant::now() + timeout;
        // Held until the commit or the undoing is done.
        let _lock = lock(&self.lock, deadline)?;
        // Another gf may have moved the file aside while this one waited:
        // what is written to it is lost.
        if !self.is_current() {
            return Ok(Wrote::Stale);
        }
        guarded(|| {
            // `begin_write` waits for another writer without end. Within this
            // process, or one that does not take the lock, there may be one.
            let mut transaction = loop {
                match in_redb(|| self.database.try_begin_write()) {
                    Err(TransactionError::WouldBlock) if Instant::now() < deadline => {
                        thread::sleep(RETRY);
                    }
                    begun => break begun.map_err(transaction_error)?,
                }
            };
            if run(&mut transaction) {
                in_redb(|| transaction.commit()).map_err(|e| match e {
                    ::redb::CommitError::Storage(e) => storage_error(e),
                    e => StoreError::Other(e.to_string()),
                })
            } else {
                in_redb(|| transaction.abort()).map_err(storage_error)
            }
        })
        .map(|()| Wrote::Done)
    }
}
