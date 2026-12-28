use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::redb::Redb;
use crate::backend::{Backend, Row, Tables, TablesMut, Wrote};
use crate::{Collection, Key, KeyError, KeyReader, KeyWriter, Store, StoreError};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pair {
    scope: String,
    id: String,
}

impl Key for Pair {
    fn write(&self, w: &mut KeyWriter) {
        w.text(&self.scope).text(&self.id);
    }

    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self {
            scope: r.text()?,
            id: r.text()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Value {
    n: u64,
}

const ROWS: Collection<Pair, Value> = Collection::new("rows", 1);

fn pair(scope: &str, id: &str) -> Pair {
    Pair {
        scope: scope.into(),
        id: id.into(),
    }
}

fn value(n: u64) -> Value {
    Value { n }
}

fn put(store: &Store, key: &Pair, n: u64) -> Result<(), StoreError> {
    store.write(|tx| tx.put(&ROWS, key, &value(n)))
}

fn keys(store: &Store) -> Vec<Pair> {
    store
        .read(|tx| tx.list(&ROWS))
        .expect("list")
        .into_iter()
        .map(|row| row.expect("row").0)
        .collect()
}

/// Runs `test` on both backends.
fn each_backend(test: impl Fn(Store)) {
    let dir = tempfile::tempdir().expect("dir");
    test(Store::new(dir.path().join("store.redb")));
    test(Store::in_memory());
}

#[test]
fn what_is_put_can_be_read_and_removed() {
    each_backend(|store| {
        let key = pair("a", "1");
        let get = || store.read(|tx| tx.get(&ROWS, &key)).expect("get");
        assert_eq!(get(), None, "nothing was ever written");
        assert!(keys(&store).is_empty());
        put(&store, &key, 1).expect("put");
        assert_eq!(get(), Some(value(1)));
        put(&store, &key, 2).expect("put");
        assert_eq!(get(), Some(value(2)));
        store.write(|tx| tx.remove(&ROWS, &key)).expect("remove");
        assert_eq!(get(), None);
        store.write(|tx| tx.remove(&ROWS, &key)).expect("again");
    });
}

#[test]
fn a_list_is_in_key_order_and_a_prefix_takes_whole_parts() {
    each_backend(|store| {
        for (scope, id) in [
            ("ab", "c"),
            ("a", "bc"),
            ("b", ""),
            ("a", "a"),
            ("a\0", "x"),
        ] {
            put(&store, &pair(scope, id), 0).expect("put");
        }
        assert_eq!(
            keys(&store),
            [
                pair("a", "a"),
                pair("a", "bc"),
                pair("a\0", "x"),
                pair("ab", "c"),
                pair("b", ""),
            ]
        );
        let mut prefix = KeyWriter::new();
        prefix.text("a");
        let under: Vec<_> = store
            .read(|tx| tx.list_in(&ROWS, &prefix))
            .expect("list")
            .into_iter()
            .map(|row| row.expect("row").0.id)
            .collect();
        assert_eq!(under, ["a", "bc"]);
    });
}

#[test]
fn an_error_undoes_the_whole_write() {
    each_backend(|store| {
        put(&store, &pair("a", "kept"), 1).expect("put");
        let failed: Result<(), StoreError> = store.write(|tx| {
            tx.put(&ROWS, &pair("a", "new"), &value(2))?;
            tx.remove(&ROWS, &pair("a", "kept"))?;
            assert_eq!(tx.list(&ROWS)?.len(), 1, "seen inside");
            Err(StoreError::Other("no".into()))
        });
        assert!(matches!(failed, Err(StoreError::Other(_))));
        assert_eq!(keys(&store), [pair("a", "kept")]);
    });
}

#[test]
fn the_bytes_of_a_key_are_fixed() {
    let bytes = |key: &Pair| {
        let mut w = KeyWriter::new();
        key.write(&mut w);
        w.as_bytes().to_vec()
    };
    assert_eq!(bytes(&pair("claude", "a")), b"claude\0\0a\0\0");
    assert_eq!(bytes(&pair("a\0b", "")), b"a\0\xffb\0\0\0\0");
    assert_ne!(bytes(&pair("a", "bc")), bytes(&pair("ab", "c")));
    let mut w = KeyWriter::new();
    w.u64(258);
    assert_eq!(w.as_bytes(), [0, 0, 0, 0, 0, 0, 1, 2]);

    let mut sorted = ["", "\0", "\0a", "a", "a\0", "a\u{1}", "ab", "b", "로그인"];
    sorted.sort_unstable();
    let encoded: Vec<_> = sorted.iter().map(|s| bytes(&pair(s, "z"))).collect();
    assert!(encoded.is_sorted(), "{encoded:?}");
    for text in sorted {
        let key = pair(text, "\0\0");
        let encoded = bytes(&key);
        let mut r = KeyReader::new(&encoded);
        assert_eq!(Pair::read(&mut r), Ok(key));
        assert!(r.finished());
    }
    for broken in [&b"a"[..], b"a\0", b"a\0\x01", b"\xff\0\0"] {
        assert_eq!(KeyReader::new(broken).text(), Err(KeyError), "{broken:?}");
    }
}

#[test]
fn a_bad_row_is_an_error_of_its_own() {
    each_backend(|store| {
        const RAW: Collection<Pair, serde_json::Value> = Collection::new("rows", 1);
        let (good, bad) = (pair("a", "good"), pair("a", "bad"));
        put(&store, &good, 1).expect("put");
        store
            .write(|tx| tx.put(&RAW, &bad, &serde_json::json!("text")))
            .expect("put");

        let got = store.read(|tx| tx.get(&ROWS, &bad));
        assert!(
            matches!(
                got,
                Err(StoreError::Decode {
                    collection: "rows",
                    ..
                })
            ),
            "{got:?}"
        );
        let rows = store.read(|tx| tx.list(&ROWS)).expect("list");
        assert!(matches!(&rows[..], [Err(_), Ok((key, _))] if *key == good));
    });
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("dir")
        .map(|e| e.expect("entry").path())
        .collect()
}

fn set_aside(dir: &Path) -> Option<PathBuf> {
    files(dir)
        .into_iter()
        .find(|p| p.to_string_lossy().contains("unreadable"))
}

#[test]
fn nothing_is_touched_until_a_call() {
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::new(dir.path().join("data/store.redb"));
    assert!(files(dir.path()).is_empty());
    put(&store, &pair("a", "1"), 1).expect("put");
    assert!(store.path().is_file());
    #[cfg(unix)] // Windows keeps the folder's permissions.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.path())
            .expect("file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_file_that_is_no_database_is_set_aside_whole() {
    // Some other file; one that looks like the start of a database.
    for junk in [&b"not a database at all, truly"[..], &[7; 9000]] {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("store.redb");
        std::fs::write(&path, junk).expect("write");
        let store = Store::new(&path);
        put(&store, &pair("a", "1"), 1).expect("put");
        assert_eq!(keys(&store).len(), 1);
        let aside = set_aside(dir.path()).expect("set aside");
        assert_eq!(std::fs::read(aside).expect("read"), junk);
    }
}

#[test]
fn a_database_cut_short_is_set_aside() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("store.redb");
    put(&Store::new(&path), &pair("a", "1"), 1).expect("put");
    let whole = std::fs::read(&path).expect("read");
    for len in [whole.len() / 2, 100, 5] {
        std::fs::write(&path, &whole[..len]).expect("cut");
        let store = Store::new(&path);
        put(&store, &pair("a", "2"), 2).expect("put");
        let aside = set_aside(dir.path()).unwrap_or_else(|| panic!("{len}: not set aside"));
        assert_eq!(std::fs::read(&aside).expect("read"), &whole[..len]);
        std::fs::remove_file(aside).expect("remove");
    }
}

#[test]
fn a_file_damaged_while_open_is_set_aside_by_the_call_that_finds_it() {
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::new(dir.path().join("store.redb"));
    put(&store, &pair("a", "1"), 1).expect("put");
    {
        use std::io::Write;
        let mut file = std::fs::File::options()
            .write(true)
            .open(store.path())
            .expect("open");
        file.write_all(&[7; 64]).expect("overwrite");
    }
    assert_eq!(store.take_set_aside(), None);
    let failed = put(&store, &pair("a", "2"), 2);
    assert!(matches!(failed, Err(StoreError::Damaged(_))), "{failed:?}");
    let aside = set_aside(dir.path()).expect("set aside");
    assert_eq!(store.take_set_aside(), Some(aside));
    assert_eq!(store.take_set_aside(), None, "told once");

    put(&store, &pair("a", "3"), 3).expect("opened anew");
    assert_eq!(keys(&store), [pair("a", "3")]);
}

/// The header is whole, so redb opens the file and panics on what it then
/// finds.
#[test]
fn a_damaged_page_is_an_error_and_never_a_panic() {
    const PAGE: usize = 4096;
    let long = |n: u64| pair("a", &format!("{n:0200}"));
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("whole.redb");
    let store = Store::new(&path);
    store
        .write(|tx| (0..50).try_for_each(|n| tx.put(&ROWS, &long(n), &value(n))))
        .expect("fill");
    drop(store);
    let whole = std::fs::read(&path).expect("read");
    let pages =
        (1..whole.len() / PAGE).filter(|page| whole[page * PAGE..][..PAGE].iter().any(|b| *b != 0));

    let mut damaged = [0, 0];
    for at in pages.flat_map(|page| [0, 2, 3, 8, 12].map(|byte| page * PAGE + byte)) {
        for writing in [false, true] {
            let dir = tempfile::tempdir().expect("dir");
            let path = dir.path().join("store.redb");
            let mut bytes = whole.clone();
            bytes[at] = 0xff;
            std::fs::write(&path, bytes).expect("damage");
            let store = Store::new(&path);
            let done = if writing {
                store.write(|tx| {
                    tx.put(&ROWS, &long(100), &value(1))?;
                    tx.remove(&ROWS, &long(7))
                })
            } else {
                store.read(|tx| tx.list(&ROWS)).map(|_| ())
            };
            match done {
                Ok(()) => {}
                Err(StoreError::Damaged(_)) => {
                    damaged[usize::from(writing)] += 1;
                    assert!(store.take_set_aside().is_some_and(|p| p.is_file()), "{at}");
                    put(&store, &pair("a", "next"), 1).expect("starts over");
                    assert_eq!(keys(&store), [pair("a", "next")]);
                }
                Err(error) => panic!("byte {at}, writing {writing}: {error}"),
            }
        }
    }
    assert!(damaged.iter().all(|n| *n > 0), "{damaged:?}");
}

#[test]
fn a_panic_of_the_callers_own_is_left_to_unwind() {
    each_backend(|store| {
        put(&store, &pair("a", "1"), 1).expect("put");
        for writing in [false, true] {
            let panicked = catch_unwind(AssertUnwindSafe(|| {
                if writing {
                    let _ = store.write(|tx| -> Result<(), StoreError> {
                        tx.put(&ROWS, &pair("a", "2"), &value(2))?;
                        panic!("mine");
                    });
                } else {
                    let _ = store.read(|_| -> Result<(), StoreError> { panic!("mine") });
                }
            }));
            let panicked = panicked.expect_err("panics");
            assert_eq!(panicked.downcast_ref(), Some(&"mine"));
        }
        assert_eq!(store.take_set_aside(), None);
        assert_eq!(keys(&store), [pair("a", "1")]);
        put(&store, &pair("a", "3"), 3).expect("put");
    });
}

#[test]
fn a_file_put_in_the_place_of_the_open_one_is_the_one_used() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("store.redb");
    let timeout = Duration::from_secs(5);
    let store = Store::new(&path);
    put(&store, &pair("a", "old"), 1).expect("put");
    let (stale, _) = Redb::open(&path, timeout).expect("open");
    // As another gf does with a damaged one.
    std::fs::rename(&path, dir.path().join("moved")).expect("move away");
    put(&Store::new(&path), &pair("a", "new"), 2).expect("another gf");

    assert_eq!(keys(&store), [pair("a", "new")]);
    assert!(!stale.is_current());
    assert_eq!(stale.set_aside(timeout).expect("nothing to move"), None);
    let wrote = stale.write(timeout, &mut |_| panic!("not into this one"));
    assert_eq!(wrote.expect("no error"), Wrote::Stale);
    assert!(path.is_file());
}

/// Another gf moves the file away while a write waits for the lock.
#[test]
fn a_write_that_waited_goes_into_the_file_that_is_there_then() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("store.redb");
    let store = Store::new(&path);
    put(&store, &pair("a", "old"), 1).expect("put");
    let lock = std::fs::File::options()
        .write(true)
        .open(path.with_extension("lock"))
        .expect("lock file");
    lock.lock().expect("lock");
    std::thread::scope(|scope| {
        let write = scope.spawn(|| put(&store, &pair("a", "new"), 2));
        // Long enough to be past the look at the file.
        std::thread::sleep(Duration::from_millis(200));
        assert!(!write.is_finished());
        std::fs::rename(&path, dir.path().join("moved")).expect("move away");
        drop(lock);
        write.join().expect("no panic").expect("written");
    });
    assert_eq!(keys(&Store::new(&path)), [pair("a", "new")]);
    assert_eq!(set_aside(dir.path()), None, "the new one is not damaged");
}

#[test]
fn a_path_that_cannot_be_opened_stays_and_is_tried_again() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("store.redb");
    std::fs::create_dir(&path).expect("in the way");
    let store = Store::new(&path);
    assert!(put(&store, &pair("a", "1"), 1).is_err());
    assert!(path.is_dir());
    assert_eq!(set_aside(dir.path()), None);
    std::fs::remove_dir(&path).expect("out of the way");
    put(&store, &pair("a", "1"), 1).expect("opens now");
}

#[test]
fn a_write_waits_only_so_long_for_another() {
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::with_timeout(dir.path().join("store.redb"), Duration::from_millis(100));
    let other = store.clone();
    let inner: Result<(), StoreError> = store.write(|_| {
        assert!(matches!(
            put(&other, &pair("a", "1"), 1),
            Err(StoreError::Busy)
        ));
        Ok(())
    });
    inner.expect("outer");
}

/// A database whose every call fails as a broken disk would.
struct Broken;

impl Tables for Broken {
    fn get(&self, _: &str, _: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        Err(std::io::Error::other("disk").into())
    }

    fn scan(&self, _: &str, _: &[u8]) -> Result<Vec<Row>, StoreError> {
        Err(std::io::Error::other("disk").into())
    }
}

impl TablesMut for Broken {
    fn put(&mut self, _: &str, _: &[u8], _: &[u8]) -> Result<(), StoreError> {
        Err(std::io::Error::other("disk").into())
    }

    fn remove(&mut self, _: &str, _: &[u8]) -> Result<(), StoreError> {
        Err(std::io::Error::other("disk").into())
    }
}

impl Backend for Broken {
    fn read(&self, run: &mut dyn FnMut(&dyn Tables)) -> Result<(), StoreError> {
        run(self);
        Ok(())
    }

    fn write(
        &self,
        _: Duration,
        run: &mut dyn FnMut(&mut dyn TablesMut) -> bool,
    ) -> Result<Wrote, StoreError> {
        run(&mut Broken);
        Ok(Wrote::Done)
    }
}

#[test]
fn a_handle_with_an_io_error_is_opened_anew() {
    // The closure's error type does not tell, or it swallows the error.
    let calls: [fn(&Store); 4] = [
        |s| {
            let _ = s.read(|tx| tx.get(&ROWS, &pair("a", "1")));
        },
        |s| {
            let _: Result<(), StoreError> = s.read(|tx| {
                let _ = tx.list(&ROWS);
                Ok(())
            });
        },
        |s| {
            let _: Result<(), StoreError> = s.write(|tx| {
                let _ = tx.put(&ROWS, &pair("a", "1"), &value(1));
                Ok(())
            });
        },
        |s| {
            let _ = s.write(|tx| tx.remove(&ROWS, &pair("a", "1")));
        },
    ];
    for call in calls {
        let dir = tempfile::tempdir().expect("dir");
        let store = Store::with_backend(dir.path().join("store.redb"), Arc::new(Broken));
        call(&store);
        put(&store, &pair("a", "2"), 2).expect("a new handle");
        assert_eq!(keys(&store), [pair("a", "2")]);
    }
}

/// The variable that makes [`another_process`] one of the other gfs.
const CHILD: &str = "GF_STORE_CHILD";
const WRITES: u64 = 50;
/// For writers that never rest: the one that just wrote often gets the lock
/// again before those that wait look, which on a slow disk kept one waiting
/// for longer than gf does. gf writes now and then, and keeps for its next
/// write what found the store busy.
const PATIENT: Duration = Duration::from_secs(60);

/// Run by the tests below as a process of its own; nothing by itself.
#[test]
fn another_process() {
    let Ok(job) = std::env::var(CHILD) else {
        return;
    };
    let dir = PathBuf::from(std::env::var_os("GF_STORE_DIR").expect("dir"));
    let store = Store::with_timeout(dir.join("store.redb"), PATIENT);
    if job == "hold" {
        let held: Result<(), StoreError> = store.write(|tx| {
            tx.put(&ROWS, &pair("held", "1"), &value(1))?;
            std::fs::write(dir.join("holding"), "").expect("mark");
            std::thread::sleep(Duration::from_secs(60));
            Ok(())
        });
        held.expect("hold");
    } else {
        for i in 0..WRITES {
            put(&store, &pair(&job, &i.to_string()), i).expect("put");
        }
    }
}

struct Other(Child);

impl Other {
    fn start(dir: &Path, job: &str) -> Self {
        let child = Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", "tests::another_process", "--nocapture"])
            .env(CHILD, job)
            .env("GF_STORE_DIR", dir)
            .stdout(Stdio::null())
            .spawn()
            .expect("spawn");
        Self(child)
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn processes_writing_at_once_lose_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::with_timeout(dir.path().join("store.redb"), PATIENT);
    let mut others = [Other::start(dir.path(), "x"), Other::start(dir.path(), "y")];
    for i in 0..WRITES {
        put(&store, &pair("z", &i.to_string()), i).expect("put");
    }
    for other in &mut others {
        assert!(other.0.wait().expect("wait").success());
    }
    assert_eq!(keys(&store).len() as u64, 3 * WRITES);
}

#[test]
fn a_writer_elsewhere_makes_this_one_busy_until_it_dies() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("store.redb");
    let store = Store::with_timeout(&path, Duration::from_millis(200));
    put(&store, &pair("mine", "1"), 1).expect("put");
    let other = Other::start(dir.path(), "hold");
    let started = Instant::now();
    while !dir.path().join("holding").exists() {
        assert!(started.elapsed() < Duration::from_secs(60), "no writer");
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(matches!(
        put(&store, &pair("mine", "2"), 2),
        Err(StoreError::Busy)
    ));
    assert_eq!(keys(&store), [pair("mine", "1")], "reading goes on");
    // A gf that has yet to open gives up too, rather than wait in redb.
    let new = Store::with_timeout(&path, Duration::from_millis(200));
    let started = Instant::now();
    let read = new.read(|tx| tx.list(&ROWS));
    assert!(matches!(read, Err(StoreError::Busy)), "{read:?}");
    assert!(started.elapsed() < Duration::from_secs(10));

    drop(other);
    put(&store, &pair("mine", "2"), 2).expect("after it died");
    assert_eq!(keys(&new), [pair("mine", "1"), pair("mine", "2")]);
}
