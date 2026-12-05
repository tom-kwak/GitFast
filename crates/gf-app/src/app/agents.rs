//! AI agents in gf's shells: their hook events arrive on a local socket
//! (docs/AI_INTEGRATION.md §3.3) and update the shell they run in.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use gf_agent::install::{self, BRIDGE, Change, Target};
use gf_agent::transport::{Envelope, Listener};
use iced::Task;
use iced::futures::{SinkExt, Stream};

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::settings_view::{AgentRow, Probe};
use crate::widgets::format::tilde;

/// Whose agent settings gf reads and changes.
#[derive(Debug, Clone)]
pub(super) struct Home {
    /// The home folder (`None`: unknown, nothing to change).
    pub(super) dir: Option<PathBuf>,
    /// Take the agents' own variables (`CODEX_HOME` …) into account.
    pub(super) env: bool,
    /// The bridge shipped with gf, copied from on install.
    pub(super) bridge: Option<PathBuf>,
}

impl Home {
    /// The user's own. Tests never touch it: theirs is none unless they
    /// give one ([`Home::at`]).
    pub(super) fn user() -> Self {
        Self {
            dir: crate::platform::home_dir().filter(|_| !cfg!(test)),
            env: !cfg!(test),
            bridge: std::env::current_exe()
                .ok()
                .map(|gf| gf.with_file_name(bridge_name())),
        }
    }

    /// Only `dir`, whatever the environment says (tests).
    #[cfg(test)]
    pub(super) fn at(dir: &Path, bridge: Option<PathBuf>) -> Self {
        Self {
            dir: Some(dir.to_owned()),
            env: false,
            bridge,
        }
    }

    fn targets(&self) -> Vec<Target> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let env = self.env;
        gf_agent::provider::ALL
            .into_iter()
            .filter_map(|p| {
                install::target(p, dir, |var| env.then(|| std::env::var_os(var)).flatten())
            })
            .collect()
    }

    fn target(&self, key: &str) -> Option<Target> {
        self.targets().into_iter().find(|t| t.provider.key == key)
    }
}

/// Identity of the socket subscription: its path.
pub(super) struct Socket(pub PathBuf);

impl Hash for Socket {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "gf-agent-socket".hash(state);
        self.0.hash(state);
    }
}

/// Listens on the socket for as long as gf runs. Without a socket gf
/// works as before; agents' hooks then find nobody and do nothing.
pub(super) fn events(socket: &Socket) -> impl Stream<Item = Message> + use<> {
    let path = socket.0.clone();
    iced::stream::channel(64, async move |mut out| {
        let mut listener = match Listener::bind(&path) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "agent socket not opened");
                return;
            }
        };
        loop {
            match listener.next().await {
                Ok(envelope) => {
                    if out.send(Message::Agent(envelope)).await.is_err() {
                        return;
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "agent socket closed");
                    return;
                }
            }
        }
    })
}

impl App {
    /// Takes an agent's event into the shell it came from. Events from
    /// agents outside gf's shells, of unknown agents, or that gf does not
    /// use are dropped.
    pub(super) fn on_agent_event(&mut self, envelope: &Envelope) -> Task<Message> {
        let Some(provider) = gf_agent::provider::find(&envelope.provider) else {
            return Task::none();
        };
        let Some(id) = envelope.terminal.as_deref().and_then(|t| t.parse().ok()) else {
            return Task::none();
        };
        let Some(event) = gf_agent::event::parse(provider, &envelope.payload) else {
            return Task::none();
        };
        // Only the kind of event goes to the log: the rest holds the
        // user's prompts and code.
        tracing::debug!(
            agent = provider.key,
            shell = id,
            kind = event.kind.name(),
            "agent event"
        );
        let active = self.active;
        if let Some((i, tab)) = self
            .tabs
            .iter_mut()
            .enumerate()
            .find(|(_, t)| t.terminal.owns(id))
            && tab
                .terminal
                .agent_event(id, provider, &event, i == active, Instant::now())
        {
            self.refresh_agent_cards();
        }
        Task::none()
    }

    /// Hands the agents in every tab's shells to every tab's worktree
    /// cards (a tab's cards show all trees of its repository, whichever
    /// tab their agents run in).
    pub(super) fn refresh_agent_cards(&mut self) {
        let agents: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.terminal.agent_cards())
            .collect();
        for tab in &mut self.tabs {
            tab.worktrees.set_agents(agents.clone());
        }
    }

    /// After each message: a finished turn shown on screen has been seen,
    /// and shells that went back to their prompt took their agent along.
    pub(super) fn settle_agents(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.terminal.seen();
        }
        self.refresh_agent_cards();
    }

    /// The tree at `path` was looked at in WORKTREES: its agents' finished
    /// turns have been seen.
    pub(super) fn tree_seen(&mut self, path: &Path) {
        let Some(shells) = self
            .tabs
            .get(self.active)
            .map(|t| t.worktrees.agent_shells(path))
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        for tab in &mut self.tabs {
            tab.terminal.clear_done(&shells);
        }
    }

    /// Shows the shell `id` (an agent's) in its tab, with the keys.
    pub(super) fn show_agent_shell(&mut self, id: u64) -> Task<Message> {
        let Some(i) = self.tabs.iter().position(|t| t.terminal.owns(id)) else {
            self.flash(NoteKind::Info, "the agent's shell is closed");
            return Task::none();
        };
        let select = self.select_tab(i);
        let open = self.open_terminal();
        let pick = self.tabs[i].terminal.select(id);
        Task::batch([select, open, pick])
    }
}

impl App {
    /// Reads, off the UI thread, whether each agent CLI is installed and
    /// has gf's hook (TOOLS → AGENTS).
    pub(super) fn probe_agent_hooks(&mut self) -> Task<Message> {
        let targets = self.agent_home.targets();
        if self.settings_page.agents.is_empty() {
            self.settings_page.agents = targets
                .iter()
                .map(|t| AgentRow {
                    provider: t.provider,
                    file: t.file.clone(),
                    found: false,
                    hook: Probe::Checking,
                })
                .collect();
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || targets.iter().map(read_row).collect())
                    .await
                    .unwrap_or_default()
            },
            Message::AgentHooks,
        )
    }

    /// Asks before changing an agent's settings file.
    pub(super) fn ask_agent_hook(&mut self, key: &'static str, install: bool) -> Task<Message> {
        let Some(target) = self.agent_home.target(key) else {
            return Task::none();
        };
        let file = tilde(&target.file);
        let name = target.provider.name;
        let (title, body, label) = if install {
            let mut body = vec![
                format!("Add gf's hook to {file}?"),
                format!(
                    "{name} started in gf's terminals then tells gf what it does: \
                     its tools, subagents and when it asks for permission. \
                     Outside gf the hook does nothing."
                ),
                format!(
                    "The file as it is now is kept as {}. Remove takes the hook out again.",
                    tilde(&install::backup_path(&target.file))
                ),
            ];
            if key == "codex" {
                body.push("Codex asks once to trust a new hook: approve it in /hooks.".into());
            }
            (format!("Connect {name}"), body, "Install")
        } else {
            (
                format!("Disconnect {name}"),
                vec![
                    format!("Take gf's hook out of {file}?"),
                    "Your own hooks stay.".into(),
                ],
                "Remove",
            )
        };
        self.confirm(Confirm::change(
            "agent-hook",
            title,
            body,
            label,
            Purpose::AgentHook(key, install),
        ))
    }

    /// Changes the settings file off the UI thread. Installing first copies
    /// the bridge where it stays put (gf's data folder), so the hook keeps
    /// working when gf is moved or updated.
    pub(super) fn apply_agent_hook(&mut self, key: &'static str, install: bool) -> Task<Message> {
        let Some(target) = self.agent_home.target(key) else {
            return Task::none();
        };
        let bin = self.paths.data_dir().join("bin");
        let shipped = self.agent_home.bridge.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let change = if install {
                        Change::Install(place_bridge(shipped.as_deref(), &bin)?)
                    } else {
                        Change::Remove
                    };
                    install::apply(&target, &change).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |result| Message::AgentHookApplied(key, install, result),
        )
    }

    pub(super) fn agent_hook_applied(
        &mut self,
        key: &'static str,
        install: bool,
        result: Result<(), String>,
    ) -> Task<Message> {
        let name = gf_agent::provider::find(key).map_or(key, |p| p.name);
        match result {
            Ok(()) if install => self.flash(
                NoteKind::Info,
                format!("{name} reports to gf from its next start in a gf terminal"),
            ),
            Ok(()) => self.flash(NoteKind::Info, format!("{name} no longer reports to gf")),
            Err(error) => self.flash(NoteKind::Error, format!("{name}: {error}")),
        }
        self.probe_agent_hooks()
    }
}

/// One agent's row, read from disk.
fn read_row(target: &Target) -> AgentRow {
    AgentRow {
        provider: target.provider,
        file: target.file.clone(),
        found: target
            .provider
            .programs
            .iter()
            .any(|p| on_path(p, gf_core::tool_path::tool_path())),
        hook: match install::state(target) {
            Ok(state) => Probe::Known(state),
            Err(error) => Probe::Failed(error.to_string()),
        },
    }
}

/// Whether `program` is in a folder of `path` (npm puts `.cmd` wrappers on
/// Windows).
fn on_path(program: &str, path: &std::ffi::OsStr) -> bool {
    std::env::split_paths(path).any(|dir| {
        ["", std::env::consts::EXE_SUFFIX, ".cmd"]
            .iter()
            .any(|ext| {
                let mut name = OsString::from(program);
                name.push(ext);
                dir.join(name).is_file()
            })
    })
}

fn bridge_name() -> String {
    format!("{BRIDGE}{}", std::env::consts::EXE_SUFFIX)
}

/// Copies the bridge shipped beside gf into `bin` and returns where it is.
fn place_bridge(shipped: Option<&Path>, bin: &Path) -> Result<PathBuf, String> {
    let name = bridge_name();
    let Some(shipped) = shipped.filter(|s| s.is_file()) else {
        return Err(format!(
            "{name} is not beside gf (a development build: cargo build -p gf-agent)"
        ));
    };
    std::fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let placed = bin.join(&name);
    // Replaced whole: an agent may be running the old copy right now.
    let temp = bin.join(format!("{name}.new"));
    std::fs::copy(shipped, &temp).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &placed).map_err(|e| e.to_string())?;
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_on_the_path_given() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("claude"), "").expect("file");
        let path = std::env::join_paths([dir.path()]).expect("path");
        assert!(on_path("claude", &path));
        assert!(!on_path("codex", &path));
    }

    #[test]
    fn a_home_for_tests_ignores_the_environment() {
        let dir = tempfile::tempdir().expect("dir");
        let home = Home::at(dir.path(), None);
        let claude = home.target("claude").expect("claude");
        assert!(claude.file.starts_with(dir.path()));
        assert_eq!(home.targets().len(), gf_agent::provider::ALL.len());
    }
}
