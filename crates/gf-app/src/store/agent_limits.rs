//! The limits of the agents' plans, and when each agent was asked for them.
//! Kept so that several gfs ask once between them, and a new one has
//! something to show. The agents tell them again: nothing is lost with this.

use gf_agent::limits::{Limits, Window};
use gf_store::{Collection, Key, KeyError, KeyReader, KeyWriter, Store, StoreError, WriteTx};
use serde::{Deserialize, Serialize};

use super::readable;

/// One for each agent gf knows.
pub(super) const LIMITS: Collection<AgentKey, StoredLimits> = Collection::new("agent-limits", 1);

/// What an agent told is good for this long.
pub(crate) const FRESH_SECS: u64 = 5 * 60;
/// How long after one question the next may follow, answered or not.
const ASK_SECS: u64 = 10 * 60;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct AgentKey {
    agent: String,
}

impl AgentKey {
    fn new(agent: &str) -> Self {
        Self {
            agent: agent.to_owned(),
        }
    }
}

impl Key for AgentKey {
    fn write(&self, w: &mut KeyWriter) {
        w.text(&self.agent);
    }

    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self { agent: r.text()? })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredLimits {
    /// Empty until the agent told any.
    windows: Vec<StoredWindow>,
    told_secs: u64,
    asked_secs: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredWindow {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<String>,
    used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resets_secs: Option<u64>,
}

impl StoredLimits {
    fn limits(&self) -> Option<Limits> {
        let windows = self.windows.iter().map(|w| Window {
            name: w.name.clone(),
            of: w.of.clone(),
            used: w.used_percent,
            resets: w.resets_secs,
        });
        (!self.windows.is_empty()).then(|| Limits {
            windows: windows.collect(),
            at: self.told_secs,
        })
    }
}

/// Whether `limits` are too old to go by: told a while ago, or of a window
/// that started over since.
pub(crate) fn stale(limits: &Limits, now: u64) -> bool {
    !within(limits.at, FRESH_SECS, now) || limits.current(now).count() < limits.windows.len()
}

/// Whether `at` is less than `secs` ago. Not when it is still to come: a
/// clock that was ahead once would hold everything up.
fn within(at: u64, secs: u64, now: u64) -> bool {
    now.checked_sub(at).is_some_and(|ago| ago < secs)
}

/// Keeps what `agent` told, unless it told later things to another gf.
pub(crate) fn tell(tx: &mut WriteTx<'_>, agent: &str, limits: &Limits) -> Result<(), StoreError> {
    let key = AgentKey::new(agent);
    let mut stored = readable(&tx.reading(), &LIMITS, &key)?.unwrap_or_default();
    if stored.told_secs > limits.at {
        return Ok(());
    }
    stored.told_secs = limits.at;
    stored.windows = limits
        .windows
        .iter()
        .map(|w| StoredWindow {
            name: w.name.clone(),
            of: w.of.clone(),
            used_percent: w.used,
            resets_secs: w.resets,
        })
        .collect();
    tx.put(&LIMITS, &key, &stored)
}

/// What is stored of `agent`, and whether this gf is to ask it: then no
/// other does for a while.
pub(crate) fn look(
    store: &Store,
    agent: &str,
    now: u64,
) -> Result<(Option<Limits>, bool), StoreError> {
    let key = AgentKey::new(agent);
    let wants = |stored: &StoredLimits| {
        stored.limits().is_none_or(|l| stale(&l, now)) && !within(stored.asked_secs, ASK_SECS, now)
    };
    // Mostly nothing is to be written, which every gf would wait for.
    let stored = store.read(|tx| readable(tx, &LIMITS, &key))?;
    let stored = stored.unwrap_or_default();
    if !wants(&stored) {
        return Ok((stored.limits(), false));
    }
    store.write(|tx| {
        let mut stored = readable(&tx.reading(), &LIMITS, &key)?.unwrap_or_default();
        let ask = wants(&stored);
        if ask {
            stored.asked_secs = now;
            tx.put(&LIMITS, &key, &stored)?;
        }
        Ok((stored.limits(), ask))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(used: f64, at: u64) -> Limits {
        Limits {
            windows: vec![Window {
                name: "5h".into(),
                of: None,
                used,
                resets: Some(100_000),
            }],
            at,
        }
    }

    #[test]
    fn two_gfs_ask_once_and_share_the_answer() {
        let dir = tempfile::tempdir().expect("dir");
        let store = || Store::new(dir.path().join("store.redb"));
        let (one, two) = (store(), store());
        let look = |store: &Store, now| super::look(store, "claude", now).expect("look");
        let tell = |store: &Store, limits: &Limits| {
            store
                .write(|tx| super::tell(tx, "claude", limits))
                .expect("tell");
        };
        assert_eq!(look(&one, 10_000), (None, true));
        assert_eq!(look(&two, 10_001), (None, false));
        tell(&one, &limits(39.0, 10_002));
        assert_eq!(look(&two, 10_003), (Some(limits(39.0, 10_002)), false));
        // Old after five minutes; asked again after ten.
        assert!(!look(&two, 10_400).1);
        assert!(look(&two, 10_600).1);
        assert!(!look(&one, 10_601).1);
        // In use meanwhile: nothing to ask.
        tell(&two, &limits(50.0, 11_190));
        tell(&one, &limits(45.0, 11_000));
        assert_eq!(look(&one, 11_201), (Some(limits(50.0, 11_190)), false));
        // Another agent is another matter.
        assert!(super::look(&one, "codex", 11_201).expect("look").1);
        // A window started over, and a clock that was ahead.
        tell(&one, &limits(99.0, 99_990));
        assert!(look(&one, 100_001).1);
        assert!(look(&one, 50_000).1);
    }
}
