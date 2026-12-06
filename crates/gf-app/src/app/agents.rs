//! AI agents in gf's shells: their hook events arrive on a local socket
//! (docs/AI_INTEGRATION.md §3.3) and update the shell they run in.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gf_agent::install::{self, BRIDGE, Change, Target};
use gf_agent::transport::{Envelope, Listener};
use iced::Task;
use iced::futures::{SinkExt, Stream};

use super::claude_permission;
use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::changes::AgentFile;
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

/// Listens on the socket for as long as gf runs. Shells name the socket to
/// their agents only once gf listens; without it gf works as before.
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
        if out.send(Message::AgentSocket(true)).await.is_err() {
            return;
        }
        // Failed connections are retried inside; this ends only if the
        // listener's task died.
        while let Some(envelope) = listener.next().await {
            if out.send(Message::Agent(envelope)).await.is_err() {
                return;
            }
        }
        tracing::warn!("agent socket closed");
        let _ = out.send(Message::AgentSocket(false)).await;
    })
}

impl App {
    /// Refreshes the existing shared copy without touching agent settings.
    pub(super) fn refresh_agent_bridge(&self) -> Task<Message> {
        let Some(shipped) = self
            .agent_home
            .bridge
            .clone()
            .filter(|_| self.agent_home.dir.is_some())
        else {
            return Task::none();
        };
        let placed = self.paths.data_dir().join("bin").join(bridge_name());
        Task::future(async move {
            match tokio::task::spawn_blocking(move || refresh_bridge(&shipped, &placed)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "agent bridge refresh failed"),
                Err(error) => tracing::warn!(%error, "agent bridge refresh task failed"),
            }
        })
        .discard()
    }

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
        {
            if !tab.terminal.accepts_agent_hook(id, provider) {
                return Task::none();
            }
            let changed =
                tab.terminal
                    .agent_event(id, provider, &event, i == active, Instant::now());
            let watch = if provider.key == "claude"
                && event.subagent.is_none()
                && matches!(event.kind, gf_agent::EventKind::PermissionAsked(Some(_)))
                && let Some(request) =
                    claude_permission::Request::from_hook(&envelope.payload, &event.session)
            {
                static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);
                let watch = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
                let (stop, watch_stop) = tokio::sync::oneshot::channel();
                tab.terminal.watch_claude_permission(id, watch, stop);
                let session = event.session.clone();
                Task::future(async move { request.denied(&session, watch_stop).await }).then(
                    move |denied| {
                        if denied {
                            Task::done(Message::ClaudePermissionRejected(id, watch))
                        } else {
                            Task::none()
                        }
                    },
                )
            } else {
                Task::none()
            };
            if changed {
                self.refresh_agent_cards();
            }
            self.observe_agent_files(id, &event);
            return watch;
        }
        Task::none()
    }

    /// Agents that stopped without saying so (Esc) wait for a prompt
    /// again, so the files the user edits next are not taken for theirs.
    pub(super) fn end_quiet_agent_turns(&mut self) {
        let now = Instant::now();
        let mut changed = false;
        for tab in &mut self.tabs {
            changed |= tab.terminal.end_quiet_turns(now);
        }
        if changed {
            self.refresh_agent_cards();
        }
    }

    pub(super) fn on_claude_permission_rejected(
        &mut self,
        shell: u64,
        watch: u64,
    ) -> Task<Message> {
        let now = Instant::now();
        if self
            .tabs
            .iter_mut()
            .any(|tab| tab.terminal.claude_permission_rejected(shell, watch, now))
        {
            self.refresh_agent_cards();
        }
        Task::none()
    }

    fn observe_agent_files(&mut self, shell: u64, event: &gf_agent::AgentEvent) {
        use gf_agent::EventKind;

        match &event.kind {
            EventKind::TurnEnded { .. } | EventKind::SessionEnded if event.subagent.is_none() => {
                for tab in &mut self.tabs {
                    tab.changes.finish_agent_turn(shell, &event.session);
                }
            }
            EventKind::PromptSubmitted | EventKind::ToolFinished(_) => {
                let Some(cwd) = &event.cwd else {
                    return;
                };
                let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .filter(|tab| cwd.starts_with(tab.repo.cwd()))
                    .max_by_key(|tab| tab.repo.cwd().components().count())
                else {
                    return;
                };
                match &event.kind {
                    EventKind::PromptSubmitted if event.subagent.is_none() => {
                        tab.changes.start_agent_turn(shell, &event.session);
                    }
                    EventKind::ToolFinished(tool) => {
                        let paths = tool.files.iter().filter_map(|path| {
                            let relative = path.strip_prefix(tab.repo.cwd()).ok()?;
                            (!relative.as_os_str().is_empty()
                                && relative.components().all(|component| {
                                    matches!(component, std::path::Component::Normal(_))
                                }))
                            .then_some(relative)
                        });
                        tab.changes.note_agent_files(
                            shell,
                            &event.session,
                            paths,
                            AgentFile::Reported,
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Watcher paths are relative to their worktree. They may include the
    /// user's own changes, so the list distinguishes them from tool reports.
    /// No paths means too many changed to list: which ones were the
    /// agent's is then unknown.
    pub(super) fn observe_agent_watch_paths(
        &mut self,
        repo: gf_core::model::RepoId,
        paths: &[PathBuf],
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.repo.id() == repo) else {
            return;
        };
        let Some((shell, session)) = self.tabs[index].changes.active_agent_turn() else {
            return;
        };
        if self
            .tabs
            .iter()
            .any(|tab| tab.terminal.agent_is_working(shell, session))
        {
            let session = session.to_owned();
            let changes = &mut self.tabs[index].changes;
            if paths.is_empty() {
                changes.lose_agent_files(shell, &session);
            } else {
                changes.note_agent_files(
                    shell,
                    &session,
                    paths.iter().map(PathBuf::as_path),
                    AgentFile::Observed,
                );
            }
        }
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
    /// has gf's hook (Settings → AGENTS).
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
                    additional_hook_file: None,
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
                        let placed = place_bridge(shipped.as_deref(), &bin)?;
                        Change::Install(crate::platform::hook_path(&placed))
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
    let hook = match install::state(target) {
        Ok(state) => Probe::Known(state),
        Err(error) => Probe::Failed(error.to_string()),
    };
    let additional_hook_file = (target.provider.key == "codex"
        && matches!(hook, Probe::Known(install::HookState::Installed(_))))
    .then(|| target.file.with_file_name("hooks.json"))
    .filter(|file| {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| install::find(&text, install::Format::Json).ok().flatten())
            .is_some()
    });
    AgentRow {
        provider: target.provider,
        file: target.file.clone(),
        found: target
            .provider
            .programs
            .iter()
            .any(|p| on_path(p, gf_core::tool_path::tool_path())),
        hook,
        additional_hook_file,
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
    replace_bridge(
        shipped,
        &placed,
        &std::fs::read(shipped).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(placed)
}

fn refresh_bridge(shipped: &Path, placed: &Path) -> io::Result<()> {
    if !shipped.is_file() {
        return Ok(());
    }
    let current = match std::fs::read(placed) {
        Ok(current) => current,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let update = std::fs::read(shipped)?;
    if current != update {
        replace_bridge(shipped, placed, &update)?;
    }
    Ok(())
}

fn replace_bridge(shipped: &Path, placed: &Path, bytes: &[u8]) -> io::Result<()> {
    let bin = placed
        .parent()
        .expect("bridge path includes its bin directory");
    // Unique staging files keep parallel launches and installs from seeing
    // or overwriting each other's work. A failed replacement leaves the old
    // copy runnable, and the next startup can retry it.
    let mut temp = tempfile::NamedTempFile::new_in(bin)?;
    temp.write_all(bytes)?;
    temp.as_file()
        .set_permissions(std::fs::metadata(shipped)?.permissions())?;
    temp.into_temp_path().persist(placed)?;
    Ok(())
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
        std::fs::write(dir.path().join("codex.cmd"), "").expect("npm launcher");
        assert!(on_path("codex", &path));
    }

    #[test]
    fn a_home_for_tests_ignores_the_environment() {
        let dir = tempfile::tempdir().expect("dir");
        let home = Home::at(dir.path(), None);
        let claude = home.target("claude").expect("claude");
        assert!(claude.file.starts_with(dir.path()));
        assert_eq!(home.targets().len(), gf_agent::provider::ALL.len());
    }

    #[test]
    fn codex_reports_a_second_file_with_a_gf_hook() {
        let dir = tempfile::tempdir().expect("dir");
        let codex = Home::at(dir.path(), None)
            .target("codex")
            .expect("Codex target");
        let bridge = dir.path().join(bridge_name());
        install::apply(&codex, &Change::Install(bridge)).expect("install inline hooks");
        let path = codex.file.with_file_name("hooks.json");
        std::fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"other"}]}]}}"#,
        )
        .expect("write unrelated hook");
        assert_eq!(read_row(&codex).additional_hook_file, None);
        std::fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"gf-agent-hook claude"}]}]}}"#,
        )
        .expect("write a second gf hook");
        assert_eq!(read_row(&codex).additional_hook_file, Some(path));
    }

    #[test]
    fn startup_refreshes_only_an_existing_bridge_when_the_binary_changes() {
        let dir = tempfile::tempdir().expect("dir");
        let shipped = dir.path().join("shipped");
        let placed = dir.path().join("installed");
        std::fs::write(&shipped, b"new").expect("write shipped bridge");
        refresh_bridge(&shipped, &placed).expect("skip a fresh installation");
        assert!(!placed.exists());

        std::fs::write(&placed, b"old").expect("write old bridge");
        refresh_bridge(&shipped, &placed).expect("refresh existing bridge");
        assert_eq!(std::fs::read(&placed).expect("read replacement"), b"new");
        let updated = std::fs::metadata(&placed)
            .expect("replacement metadata")
            .modified();
        refresh_bridge(&shipped, &placed).expect("skip an identical bridge");
        assert_eq!(
            updated.expect("replacement time"),
            std::fs::metadata(&placed)
                .expect("bridge metadata")
                .modified()
                .expect("bridge time")
        );
        refresh_bridge(&dir.path().join("missing"), &placed).expect("skip a missing package");
        assert_eq!(
            std::fs::read(&placed).expect("preserve installation"),
            b"new"
        );
    }
}
