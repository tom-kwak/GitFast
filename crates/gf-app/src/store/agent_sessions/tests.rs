use serde_json::Value;

use super::*;

struct Data {
    dir: tempfile::TempDir,
}

impl Data {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        Self { dir }
    }

    /// Another gf on the same data.
    fn store(&self) -> Store {
        Store::new(self.dir.path().join("store.redb"))
    }

    fn update(&self, store: &Store, changes: &[Change]) {
        update(store, changes).expect("update");
    }

    /// What a gf started now reads.
    fn load(&self) -> History {
        load(&self.store()).expect("load")
    }
}

fn record(session: &str, title: &str, used: u64) -> Record {
    Record {
        agent: "claude".into(),
        session: session.into(),
        title: title.into(),
        titled: true,
        cwd: "/r".into(),
        transcript: None,
        used,
        seen: used,
        role: None,
        usage: None,
    }
}

#[test]
fn the_role_of_a_session_survives_a_restart() {
    let data = Data::new();
    let mut a = record("a", "x", 1);
    a.role = Some(Assigned {
        given: Some(gf_agent::role::TakenBy::InstructionsDir),
        ..Assigned::written("Speak in rhymes")
    });
    data.update(&data.store(), &[Change::Prompted(a.clone())]);
    assert_eq!(data.load().find("claude", "a"), Some(&a));
}

#[test]
fn what_a_session_took_survives_a_restart_and_its_next_prompt() {
    let data = Data::new();
    let usage = Usage {
        began: 1,
        worked_ms: 2,
        tokens: 3,
        cost_nanos: Some(4),
        read_bytes: 5,
    };
    let used = Change::Used {
        agent: "claude".into(),
        session: "a".into(),
        usage: usage.clone(),
    };
    data.update(&data.store(), &[prompted("a", 1), used]);
    data.update(&data.store(), &[prompted("a", 2)]);
    let read = data.load();
    assert_eq!(read.find("claude", "a").expect("a").usage, Some(usage));
}

fn prompted(session: &str, used: u64) -> Change {
    Change::Prompted(record(session, "x", used))
}

fn forgotten(session: &str) -> Change {
    Change::Forgotten {
        agent: "claude".into(),
        session: session.into(),
    }
}

fn ids(history: &History) -> Vec<&str> {
    history.iter().map(|r| r.session.as_str()).collect()
}

fn hidden(history: &History) -> Vec<&str> {
    history.hidden().map(|(_, session)| session).collect()
}

#[test]
fn two_gfs_keep_each_others_sessions() {
    let data = Data::new();
    let (one, two) = (data.store(), data.store());
    data.update(&one, &[prompted("old", 1), prompted("both", 2)]);
    data.update(&two, &[prompted("a", 3), forgotten("old")]);
    data.update(
        &one,
        &[
            prompted("b", 4),
            // Forgotten meanwhile: a title or a look does not bring it back.
            Change::Retitled {
                agent: "claude".into(),
                session: "old".into(),
                title: "New".into(),
            },
            Change::Seen {
                agent: "claude".into(),
                session: "old".into(),
                at: 9,
            },
        ],
    );
    let kept = data.load();
    assert_eq!(ids(&kept), ["b", "a", "both"]);
    assert!(kept.hides("claude", "old"));
    // A prompt does.
    data.update(&two, &[prompted("old", 5)]);
    assert_eq!(ids(&data.load())[0], "old");
    assert!(hidden(&data.load()).is_empty());
}

#[test]
fn updates_at_the_same_time_are_all_kept() {
    let data = Data::new();
    std::thread::scope(|threads| {
        for i in 0..16 {
            let data = &data;
            threads.spawn(move || {
                data.update(&data.store(), &[prompted(&format!("s{i}"), i)]);
            });
        }
    });
    assert_eq!(data.load().iter().count(), 16);
}

#[test]
fn it_survives_a_restart_without_prompts_or_deleted_sessions() {
    let data = Data::new();
    let store = data.store();
    let kept = data.dir.path().join("kept.jsonl");
    std::fs::write(&kept, "").expect("transcript");
    let mut a = record("a", "로그인", 1);
    a.transcript = Some(kept);
    let mut b = record("b", "gone", 2);
    b.transcript = Some(data.dir.path().join("deleted.jsonl"));
    let mut c = record("c", "my secret prompt", 3);
    c.titled = false;
    data.update(&store, &[a.clone(), b, c].map(Change::Prompted));
    let loaded = data.load();
    assert_eq!(ids(&loaded), ["c", "a"]);
    assert_eq!(loaded.find("claude", "a"), Some(&a));
    assert_eq!(loaded.find("claude", "c").expect("c").title, "");
    let bytes = std::fs::read(store.path()).expect("database");
    assert!(!bytes.windows(6).any(|w| w == b"secret"));
    // The deleted one leaves the database with the next write.
    data.update(&store, &[prompted("d", 4)]);
    let rows = store.read(|tx| tx.list(&SESSIONS)).expect("list");
    assert_eq!(rows.len(), 3);
}

#[test]
fn the_oldest_leave_the_database() {
    let data = Data::new();
    let store = data.store();
    let changes: Vec<_> = (0..=200).map(|i| prompted(&format!("s{i}"), i)).collect();
    data.update(&store, &changes);
    assert_eq!(
        store.read(|tx| tx.list(&SESSIONS)).expect("list").len(),
        200
    );
    assert!(data.load().find("claude", "s0").is_none());

    let changes: Vec<_> = (0..1000).map(|i| forgotten(&format!("h{i}"))).collect();
    data.update(&store, &changes);
    data.update(&store, &[forgotten("last")]);
    let kept = data.load();
    let order = hidden(&kept);
    assert_eq!(order.len(), 1000);
    assert_eq!((order[0], order[999]), ("h1", "last"));
}

#[test]
fn a_session_forgotten_after_a_prompt_counts_as_the_latest() {
    let data = Data::new();
    let store = data.store();
    data.update(&store, &[forgotten("b"), forgotten("a")]);
    assert_eq!(hidden(&data.load()), ["b", "a"]);
    data.update(&store, &[prompted("b", 1)]);
    data.update(&store, &[forgotten("b")]);
    assert_eq!(hidden(&data.load()), ["a", "b"]);
}

#[test]
fn a_row_that_cannot_be_read_loses_only_itself() {
    const RAW: Collection<SessionKey, Value> = Collection::new("agent-sessions", 1);
    const RAW_HIDDEN: Collection<SessionKey, Value> = Collection::new("agent-sessions-hidden", 1);
    let data = Data::new();
    let store = data.store();
    data.update(&store, &[prompted("good", 2), forgotten("gone")]);
    let key = SessionKey::new("claude", "bad");
    let odd = Value::from("odd");
    store
        .write(|tx| {
            tx.put(&RAW, &key, &odd)?;
            tx.put(&RAW_HIDDEN, &key, &odd)
        })
        .expect("odd");
    let kept = data.load();
    assert_eq!((ids(&kept), hidden(&kept)), (vec!["good"], vec!["gone"]));

    // Saved again under the same key.
    data.update(&store, &[prompted("bad", 3)]);
    assert_eq!(ids(&data.load()), ["bad", "good"]);
}

#[test]
fn what_is_stored_is_named_with_its_unit() {
    const RAW: Collection<SessionKey, Value> = Collection::new("agent-sessions", 1);
    const RAW_HIDDEN: Collection<SessionKey, Value> = Collection::new("agent-sessions-hidden", 1);
    let data = Data::new();
    let store = data.store();
    data.update(&store, &[prompted("a", 7), forgotten("b")]);
    let (a, b) = (
        SessionKey::new("claude", "a"),
        SessionKey::new("claude", "b"),
    );
    let row = store
        .read(|tx| tx.get(&RAW, &a))
        .expect("get")
        .expect("row");
    assert_eq!(
        (&row["used_secs"], &row["seen_secs"]),
        (&7.into(), &7.into())
    );
    assert!(row.get("agent").is_none() && row.get("session").is_none());
    let row = store.read(|tx| tx.get(&RAW_HIDDEN, &b)).expect("get");
    assert!(row.expect("row")["forgotten_ms"].as_u64() > Some(1_700_000_000_000));
}

#[test]
fn a_later_forget_is_stamped_after_every_stored_one() {
    let data = Data::new();
    let store = data.store();
    // One that another gf stamped with a clock ahead of this one's.
    let ahead = SessionKey::new("claude", "ahead");
    let row = HiddenSession {
        forgotten_ms: u64::MAX / 2,
    };
    store
        .write(|tx| tx.put(&HIDDEN, &ahead, &row))
        .expect("put");
    data.update(&store, &[forgotten("b"), forgotten("a")]);
    assert_eq!(hidden(&data.load()), ["ahead", "b", "a"]);
    // Forgotten again, it keeps its place.
    data.update(&store, &[forgotten("b")]);
    assert_eq!(hidden(&data.load()), ["ahead", "b", "a"]);
    let kept = store.read(|tx| tx.get(&HIDDEN, &ahead)).expect("get");
    assert_eq!(kept, Some(row));
}

// Unix paths are any bytes; Windows' cannot be made wrong in the same way.
#[cfg(unix)]
#[test]
fn a_path_that_is_not_utf8_holds_back_only_its_session() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let data = Data::new();
    let store = data.store();
    let odd = PathBuf::from(OsStr::from_bytes(b"/r/\xff"));
    let mut folder = record("folder", "x", 1);
    folder.cwd.clone_from(&odd);
    let mut file = record("file", "x", 2);
    file.transcript = Some(odd);
    data.update(
        &store,
        &[
            Change::Prompted(folder),
            Change::Prompted(file),
            prompted("good", 3),
        ],
    );
    data.update(&store, &[prompted("next", 4)]);
    assert_eq!(ids(&data.load()), ["next", "good"]);
}
