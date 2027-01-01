//! Past agent sessions of a tree, below the agents in the start menu: one
//! goes on when picked, its `×` takes it off the list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_agent::history::{History, Record};

use super::{Card, Message, agents, recap};
use crate::features::context_menu::Entry;
use crate::widgets::format;

/// Sessions shown (menus do not scroll); older ones move up as those are
/// forgotten.
const RECENT: usize = 10;
/// Longest title in a menu, in columns.
const TITLE_COLS: usize = 48;

/// A session a card lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Past {
    pub record: Record,
    pub origin: Origin,
}

impl Past {
    /// What it was about, when known.
    pub fn title(&self) -> Option<&str> {
        Some(self.record.title.as_str()).filter(|t| !t.is_empty())
    }

    /// When it last got a prompt.
    pub fn used(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.record.used)
    }

    /// How long ago that was: `3h`.
    pub fn age(&self) -> String {
        let since = SystemTime::now().duration_since(self.used());
        format::age(since.unwrap_or_default())
    }
}

/// Where a session is known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// It ran in one of gf's shells.
    Gf,
    /// Only the agent's own files tell of it.
    Outside,
}

/// Which card each session belongs to, as [`agents::assign`], the last used
/// first; only those of the agents a card can start. Sessions of removed
/// trees are on none, nor are those of `outside` that `history` hides. One
/// in both is gf's, last used when either says.
pub fn assign(
    cards: &[Card],
    history: &History,
    outside: &[Record],
    starters: &[&'static str],
) -> HashMap<PathBuf, Vec<Past>> {
    let mut on: HashMap<PathBuf, Vec<Past>> = HashMap::new();
    let elsewhere: HashMap<(&str, &str), u64> = outside
        .iter()
        .map(|r| ((r.agent.as_str(), r.session.as_str()), r.used))
        .collect();
    let unseen = outside.iter().filter(|r| {
        history.find(&r.agent, &r.session).is_none() && !history.hides(&r.agent, &r.session)
    });
    let all = history
        .iter()
        .map(|r| (r, Origin::Gf))
        .chain(unseen.map(|r| (r, Origin::Outside)));
    for (record, origin) in all {
        if starters.contains(&record.agent.as_str())
            && let Some((_, card)) = agents::holder(cards, &record.cwd)
        {
            let mut record = record.clone();
            if let Some(&used) = elsewhere.get(&(record.agent.as_str(), record.session.as_str())) {
                record.used = record.used.max(used);
            }
            on.entry(card.tree.path.clone())
                .or_default()
                .push(Past { record, origin });
        }
    }
    for sessions in on.values_mut() {
        sessions.sort_by_key(|p| std::cmp::Reverse(p.record.used));
    }
    on
}

/// The latest sessions, numbered on from the `above` entries before them.
pub fn recent(path: &Path, sessions: &[Past], above: usize) -> Vec<Entry<Message>> {
    if sessions.is_empty() {
        return Vec::new();
    }
    let shown = &sessions[..sessions.len().min(RECENT)];
    std::iter::once(Entry::Separator)
        .chain(items(path, shown, above))
        .collect()
}

fn items<'a>(
    path: &'a Path,
    sessions: &'a [Past],
    above: usize,
) -> impl Iterator<Item = Entry<Message>> + 'a {
    sessions.iter().enumerate().filter_map(move |(i, past)| {
        let record = &past.record;
        let provider = gf_agent::provider::find(&record.agent)?;
        // Past nine there is no number left: the arrows reach the rest.
        let key = u32::try_from(above + i + 1)
            .ok()
            .and_then(|n| char::from_digit(n, 10))
            .unwrap_or(' ');
        let title = past.title().unwrap_or("untitled session");
        let age = past.age();
        let (from, age) = match past.origin {
            Origin::Gf => ("", age),
            Origin::Outside => (" from outside gf", format!("external · {age}")),
        };
        // A session of another terminal is not read for this.
        let age = match record.usage.as_ref().and_then(recap::worked) {
            Some(worked) => format!("{worked} · {}", recap::ago(&age)),
            None => age,
        };
        Some(
            Entry::item(
                key,
                format::truncate_columns(title, TITLE_COLS),
                format!(
                    "continue this {} session{from}, or show its shell · × or ⌘⌫ forgets it",
                    provider.name
                ),
                Message::Resume {
                    path: path.to_owned(),
                    key: provider.key,
                    session: record.session.clone(),
                },
            )
            .logo(provider.key)
            .shortcut(age)
            .removable(Message::ForgetSession {
                path: path.to_owned(),
                key: provider.key,
                session: record.session.clone(),
            }),
        )
    })
}
