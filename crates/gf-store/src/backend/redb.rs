//! redb, shared between processes. The only code that knows it.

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

use super::{Backend, Row, Tables, TablesMut};
use crate::StoreError;

/// redb's own default is 1 GiB.
const CACHE_SIZE: usize = 8 << 20;
/// Between two looks at a lock someone else holds.
const RETRY: Duration = Duration::from_millis(10);

fn definition(name: &str) -> TableDefinition<'_, &'static [u8], &'static [u8]> {
    TableDefinition::new(name)
}

pub(crate) struct Redb {
    database: Database,
    /// `store.lock`, which every gf holds to open the database and to write
    /// to it: redb's open waits without end for another process's write, so
    /// no open may meet one. Every version of gf has to keep to this.
    lock: PathBuf,
}

impl Redb {
    /// Opens the database at `path`, making one if there is none. A damaged
    /// one is moved aside first. One gf at a time, as two that find the same
    /// damaged file would otherwise move away each other's new one.
    pub(crate) fn open(path: &Path, timeout: Duration) -> Result<Self, StoreError> {
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(dir)?;
        let lock_path = path.with_extension("lock");
        // Released with the handle.
        let _lock = lock(&lock_path, Instant::now() + timeout)?;
        create_private(dir, path)?;
        let database = match open_file(path) {
            Err(Failed::Damaged(why)) => {
                let aside = set_aside(path)?;
                tracing::warn!(%why, aside = %aside.display(), "damaged store set aside");
                create_private(dir, path)?;
                open_file(path).map_err(Failed::into_error)
            }
            opened => opened.map_err(Failed::into_error),
        }?;
        Ok(Self {
            database,
            lock: lock_path,
        })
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
        match self.open_table(definition(table)) {
            Ok(table) => get_in(&table, key),
            Err(TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(table_error(e)),
        }
    }

    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError> {
        match self.open_table(definition(table)) {
            Ok(table) => scan_in(&table, prefix),
            Err(TableError::TableDoesNotExist(_)) => Ok(Vec::new()),
            Err(e) => Err(table_error(e)),
        }
    }
}

// Opening a table in a write transaction makes it.
impl Tables for WriteTransaction {
    fn get(&self, table: &str, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        get_in(
            &self.open_table(definition(table)).map_err(table_error)?,
            key,
        )
    }

    fn scan(&self, table: &str, prefix: &[u8]) -> Result<Vec<Row>, StoreError> {
        scan_in(
            &self.open_table(definition(table)).map_err(table_error)?,
            prefix,
        )
    }
}

impl TablesMut for WriteTransaction {
    fn put(&mut self, table: &str, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        let mut table = self.open_table(definition(table)).map_err(table_error)?;
        table.insert(key, value).map_err(storage_error)?;
        Ok(())
    }

    fn remove(&mut self, table: &str, key: &[u8]) -> Result<(), StoreError> {
        let mut table = self.open_table(definition(table)).map_err(table_error)?;
        table.remove(key).map_err(storage_error)?;
        Ok(())
    }
}

impl Backend for Redb {
    fn read(&self, run: &mut dyn FnMut(&dyn Tables)) -> Result<(), StoreError> {
        let transaction = self.database.begin_read().map_err(transaction_error)?;
        run(&transaction);
        Ok(())
    }

    fn write(
        &self,
        timeout: Duration,
        run: &mut dyn FnMut(&mut dyn TablesMut) -> bool,
    ) -> Result<(), StoreError> {
        let deadline = Instant::now() + timeout;
        // Held until the commit or the undoing is done.
        let _lock = lock(&self.lock, deadline)?;
        // `begin_write` waits for another writer without end. Within this
        // process, or one that does not take the lock, there may be one.
        let mut transaction = loop {
            match self.database.try_begin_write() {
                Err(TransactionError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(RETRY);
                }
                begun => break begun.map_err(transaction_error)?,
            }
        };
        if run(&mut transaction) {
            transaction.commit().map_err(|e| match e {
                ::redb::CommitError::Storage(e) => storage_error(e),
                e => StoreError::Other(e.to_string()),
            })
        } else {
            transaction.abort().map_err(storage_error)
        }
    }
}
