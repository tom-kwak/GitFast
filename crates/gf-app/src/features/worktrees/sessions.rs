//! Past agent sessions of a tree, below the agents in the start menu: one
//! goes on when picked, its `×` takes it off the list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_agent::history::{History, Record};

use super::{Card, Message, agents};
use crate::features::context_menu::Entry;
use crate::widgets::format;

/// Sessions shown (menus do not scroll); older ones move up as those are
/// forgotten.
const RECENT: usize = 10;
/// Longest title in a menu, in columns.
const TITLE_COLS: usize = 48;

/// Which card each session belongs to, as [`agents::assign`]; only those of
/// the agents a card can start. Sessions of removed trees are on none.
pub fn assign(
    cards: &[Card],
    history: &History,
    starters: &[&'static str],
) -> HashMap<PathBuf, Vec<Record>> {
    let mut on: HashMap<PathBuf, Vec<Record>> = HashMap::new();
    for record in history.iter() {
        if starters.contains(&record.agent.as_str())
            && let Some(card) = agents::holder(cards, &record.cwd)
        {
            on.entry(card.tree.path.clone())
                .or_default()
                .push(record.clone());
        }
    }
    on
}

/// The start menu's part: the latest sessions, numbered after the
/// `agents` before them.
pub fn recent(path: &Path, sessions: &[Record], agents: usize) -> Vec<Entry<Message>> {
    if sessions.is_empty() {
        return Vec::new();
    }
    let shown = &sessions[..sessions.len().min(RECENT)];
    std::iter::once(Entry::Separator)
        .chain(items(path, shown, agents))
        .collect()
}

fn items<'a>(
    path: &'a Path,
    sessions: &'a [Record],
    before: usize,
) -> impl Iterator<Item = Entry<Message>> + 'a {
    let now = SystemTime::now();
    sessions.iter().enumerate().filter_map(move |(i, record)| {
        let provider = gf_agent::provider::find(&record.agent)?;
        // Past nine there is no number left: the arrows reach the rest.
        let key = u32::try_from(before + i + 1)
            .ok()
            .and_then(|n| char::from_digit(n, 10))
            .unwrap_or(' ');
        let title = if record.title.is_empty() {
            "untitled session"
        } else {
            &record.title
        };
        let used = UNIX_EPOCH + Duration::from_secs(record.used);
        let age = format::age(now.duration_since(used).unwrap_or_default());
        Some(
            Entry::item(
                key,
                format::truncate_columns(title, TITLE_COLS),
                format!(
                    "continue this {} session, or show its shell · × or ⌘⌫ forgets it",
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
