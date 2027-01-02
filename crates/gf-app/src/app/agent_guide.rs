//! Connecting the installed AI agents for the first time: a banner under
//! the tabs, then one question for all of them (docs/AI_INTEGRATION.md §4).

use std::time::{Duration, Instant};

use gf_agent::Provider;
use iced::Task;

use super::agents::Setup;
use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::agent_guide;
use crate::features::command_log::NoteKind;
use crate::features::settings_view::Probe;

/// Within this of `:connect`, ⏎ in the question it opens was meant for it.
const ENTER_STILL_MEANT: Duration = Duration::from_millis(500);

/// Each agent asked for, and how connecting it went.
pub(super) type Connected = Vec<(&'static Provider, Result<(), String>)>;

impl App {
    /// The agents the banner offers to connect. None once one is connected,
    /// the banner was closed or Settings → Connections was seen: the user knows
    /// by then.
    pub(super) fn agents_to_guide(&self) -> Vec<&'static Provider> {
        if self.state.agent_guide_closed
            || self.state.agents_seen
            || self.settings_page.connected_agents().next().is_some()
        {
            return Vec::new();
        }
        // Also one whose settings cannot be read: connecting says why.
        let unreadable = self
            .settings_page
            .agents
            .iter()
            .filter(|row| row.found && matches!(row.hook, Probe::Failed(_)));
        self.settings_page
            .unconnected_agents()
            .chain(unreadable.filter_map(|row| gf_agent::provider::find(row.provider.key)))
            .collect()
    }

    pub(super) fn on_agent_guide(&mut self, message: agent_guide::Message) -> Task<Message> {
        match message {
            agent_guide::Message::Connect => self.ask_to_connect_agents(),
            agent_guide::Message::NotNow => {
                self.state.close_agent_guide();
                self.flash(
                    NoteKind::Info,
                    "connect agents later in Settings → Connections",
                );
                Task::none()
            }
        }
    }

    /// `:connect`: looks at the agents again first, as one may have been
    /// installed or its settings changed since gf last did.
    pub(super) fn look_and_ask_to_connect(&mut self) -> Task<Message> {
        self.connect_asked = Some(Instant::now());
        self.flash(NoteKind::Info, "looking for installed agents…");
        self.probe_agent_hooks()
    }

    /// The agents have been looked at for `:connect`.
    pub(super) fn answer_connect(&mut self) -> Task<Message> {
        // Not over what the user has opened meanwhile.
        let Some(asked) = self.connect_asked.take() else {
            return Task::none();
        };
        if self.dialog.is_some() {
            return Task::none();
        }
        let open = self.ask_to_connect_agents();
        // One this late may come up under what the user types by now.
        if asked.elapsed() > ENTER_STILL_MEANT
            && let Some(dialog) = self.dialog.as_mut()
        {
            dialog.require_click();
        }
        open
    }

    /// Keeps what went wrong with each agent where it can be read again: its
    /// row in Settings → Connections and the command log. Returns the line
    /// for the status line, empty when nothing failed.
    pub(super) fn report_setup(&mut self, results: &Connected) -> String {
        // Agents that failed for the same reason are named together.
        let mut short: Vec<(Vec<&str>, &str)> = Vec::new();
        let mut full = Vec::new();
        for (agent, result) in results {
            let failures = &mut self.settings_page.failures;
            failures.retain(|(key, _)| *key != agent.key);
            let Err(error) = result else {
                continue;
            };
            let first = error.lines().next().unwrap_or_default();
            failures.push((agent.key, first.to_owned()));
            match short.iter_mut().find(|(_, why)| *why == first) {
                Some((names, _)) => names.push(agent.name),
                None => short.push((vec![agent.name], first)),
            }
            full.push(format!("{}: {error}", agent.name));
        }
        if !full.is_empty() {
            self.log.note(
                NoteKind::Error,
                "could not change the settings of every agent",
                full,
            );
        }
        let line = |(names, why): &(Vec<&str>, &str)| format!("{}: {why}", names.join(", "));
        short.iter().map(line).collect::<Vec<_>>().join(" · ")
    }

    /// The installed agents whose settings gf cannot read, and why.
    fn unreadable_agents(&self) -> Vec<String> {
        let rows = self.settings_page.agents.iter().filter(|row| row.found);
        rows.filter_map(|row| {
            let Probe::Failed(error) = &row.hook else {
                return None;
            };
            let why = error.lines().next().unwrap_or_default();
            let file = crate::widgets::format::tilde(&row.file);
            Some(format!("{}: cannot read {file}: {why}", row.provider.name))
        })
        .collect()
    }

    /// Asks which of the installed agents to connect, all of them ticked
    /// (the banner, `:connect`).
    pub(super) fn ask_to_connect_agents(&mut self) -> Task<Message> {
        if self.connecting_agents {
            return Task::none();
        }
        let agents: Vec<_> = self.settings_page.unconnected_agents().collect();
        let unreadable = self.unreadable_agents();
        if !unreadable.is_empty() {
            self.flash(NoteKind::Error, unreadable.join(" · "));
        }
        if agents.is_empty() {
            if !unreadable.is_empty() {
                return Task::none();
            }
            let text = if self.settings_page.connected_agents().next().is_some() {
                "every agent installed here is connected"
            } else if self
                .settings_page
                .agents
                .iter()
                .any(|row| row.hook == Probe::Checking)
            {
                "still looking for installed agents: try again in a moment"
            } else {
                "no agent gf can follow was found on the PATH"
            };
            self.flash(NoteKind::Info, text);
            return Task::none();
        }
        // Short on purpose: Settings → Connections has the files and the rest.
        let body = vec![
            "Adds gf to their settings, so worktree cards show what they are doing.".to_owned(),
            "They can also message and start each other without asking you.".to_owned(),
        ];
        let keys = agents.iter().map(|agent| agent.key).collect();
        // What is agreed to depends on what is ticked: always asked.
        let question = Confirm::change(
            "agent-messages",
            "Connect AI agents",
            body,
            "Connect",
            Purpose::ConnectAgents(keys),
        )
        .always();
        let question = agents
            .iter()
            .fold(question, |question, agent| question.check(agent.name, true));
        self.confirm(question)
    }

    /// Connects those of `keys` that are `ticked`, one after another off
    /// the UI thread.
    pub(super) fn connect_ticked_agents(
        &mut self,
        keys: &[&'static str],
        ticked: &[bool],
    ) -> Task<Message> {
        let setups: Vec<Setup> = keys
            .iter()
            .zip(ticked)
            .filter(|(_, ticked)| **ticked)
            .filter_map(|(key, _)| self.agent_setup(key))
            .collect();
        if setups.is_empty() {
            self.flash(NoteKind::Info, "no agent was ticked: nothing changed");
            return Task::none();
        }
        self.connecting_agents = true;
        Task::perform(
            async move {
                let agents: Vec<_> = setups.iter().map(Setup::provider).collect();
                tokio::task::spawn_blocking(move || {
                    setups
                        .iter()
                        .map(|setup| (setup.provider(), setup.connect()))
                        .collect()
                })
                .await
                .unwrap_or_else(|e| {
                    let failed = |agent| (agent, Err(e.to_string()));
                    agents.into_iter().map(failed).collect()
                })
            },
            Message::AgentsConnected,
        )
    }

    pub(super) fn agents_connected(&mut self, results: &Connected) -> Task<Message> {
        self.connecting_agents = false;
        let failed = self.report_setup(results);
        if failed.is_empty() {
            let names: Vec<_> = results.iter().map(|(agent, _)| agent.name).collect();
            let mut text = format!("connected from the next start: {}", names.join(", "));
            for (agent, _) in results {
                if let Some(after) = self.agent_setup(agent.key).and_then(|s| s.after()) {
                    text = format!("{text} · {after}");
                }
            }
            self.flash(NoteKind::Info, text);
        } else {
            self.flash(NoteKind::Error, failed);
        }
        self.probe_agent_hooks()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::ui_sweep::Ui;
    use super::super::{Shortcut, agents, settings_view};
    use super::*;
    use crate::features::dialog;
    use crate::features::prompt::parse::PromptCommand;

    /// gf just started, with these agents installed in `home`.
    async fn with_installed(home: &Path, programs: &[&str]) -> Ui {
        // gf looks for the server by the name programs have on this system.
        let server = format!("gf-agent-mcp{}", std::env::consts::EXE_SUFFIX);
        for name in ["gf-agent-hook", &server] {
            std::fs::write(home.join(name), name).expect("shipped");
        }
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).expect("folder");
        for program in programs {
            std::fs::write(bin.join(program), "").expect("program");
        }
        let mut ui = Ui::welcome().await;
        ui.app.agent_home = agents::Home::at(home, Some(home.join("gf-agent-hook")));
        ui.app.agent_home.path = bin.into();
        let probe = ui.app.probe_agent_hooks();
        let _ = ui.finish(probe).await;
        ui
    }

    fn offered(ui: &Ui) -> Vec<&'static str> {
        ui.app.agents_to_guide().iter().map(|p| p.key).collect()
    }

    #[tokio::test]
    async fn the_banner_connects_the_ticked_agents_at_once() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex", "copilot"]).await;
        assert_eq!(offered(&ui), ["codex", "copilot"]);
        assert!(ui.shows("Connect your AI agents"));
        assert!(ui.app.dialog.is_none(), "nothing takes the keyboard");
        let config = home.path().join(".codex/config.toml");

        // Asked first, with what changes; one is left out.
        ui.click("[ connect ]").await;
        assert!(ui.shows("Connect AI agents"));
        assert!(ui.shows("without asking you"));
        assert!(!config.exists(), "asked first");
        let _ = ui.send(Message::Dialog(dialog::Message::Check(1))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        let text = std::fs::read_to_string(&config).expect("config");
        assert!(text.contains("gf-agent-hook") && text.contains("[mcp_servers.gf]"));
        assert!(!home.path().join(".copilot").exists(), "not ticked");
        assert!(
            ui.flash()
                .contains("next start: Codex · Codex asks once to trust it")
        );

        // One is connected: the user knows how by now.
        assert!(!ui.app.connecting_agents);
        assert!(offered(&ui).is_empty());
        assert!(!ui.shows("Connect your AI agents"));
    }

    #[tokio::test]
    async fn the_banner_stays_until_an_agent_is_connected_or_it_is_closed() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        // Cancelled, or nothing ticked: still there.
        ui.click("[ connect ]").await;
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert_eq!(offered(&ui), ["codex"]);
        ui.click("[ connect ]").await;
        let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(ui.flash().contains("nothing changed"));
        assert_eq!(offered(&ui), ["codex"]);

        ui.click("not now").await;
        assert!(offered(&ui).is_empty());
        assert!(!ui.app.state.agents_seen);
        let saved = crate::app::Saved::load(&ui.app.paths).state;
        assert!(saved.agent_guide_closed, "for the next start too");
        // `:connect` still asks.
        let connect = PromptCommand::ConnectAgents;
        let ask = ui.app.run_prompt_command(connect);
        let _ = ui.finish(ask).await;
        assert!(ui.shows("Connect AI agents"));
    }

    #[tokio::test]
    async fn the_new_session_window_connects_the_agent_it_starts() {
        use crate::features::new_session::Message as Window;

        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        let open = ui.app.open_new_session(home.path().into());
        let _ = ui.finish(open).await;
        assert!(ui.shows("New Session") && !ui.shows("ot connected"));
        let config = home.path().join(".codex/config.toml");

        // Picked: asked. Cancelled: back in the window, with nothing changed.
        let _ = ui.send(Message::NewSession(Window::Agent("codex"))).await;
        assert!(ui.shows("Connect Codex"), "asked first");
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert!(ui.shows("New Session") && !config.exists());

        // One that fails says so in the window, which covers the status line.
        let bridge = home.path().join("gf-agent-hook");
        std::fs::remove_file(&bridge).expect("remove");
        let _ = ui.send(Message::NewSession(Window::Agent("codex"))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(ui.shows("⚠ Codex: "));

        std::fs::write(&bridge, "gf-agent-hook").expect("shipped");
        let _ = ui.send(Message::NewSession(Window::Agent("codex"))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(config.exists());
        // Connect was the yes to starting it, too.
        assert!(ui.app.new_session.is_none(), "it starts at once");

        // Connected: picking it asks nothing, and does not start it.
        let open = ui.app.open_new_session(home.path().into());
        let _ = ui.finish(open).await;
        let _ = ui.send(Message::NewSession(Window::Agent("codex"))).await;
        assert!(ui.app.dialog.is_none() && ui.app.new_session.is_some());
    }

    #[tokio::test]
    async fn an_agent_just_connected_starts_once_gf_has_seen_it_so() {
        use super::super::agent_role_tests::row;
        use crate::features::new_session::Message as Window;
        use gf_agent::install::HookState;

        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        let after = || vec![row("codex")];
        let before = || {
            vec![settings_view::AgentRow {
                hook: settings_view::Probe::Known(HookState::Absent),
                ..row("codex")
            }]
        };
        for seen in [true, false] {
            ui.app.settings_page.agents = before();
            let open = ui.app.open_new_session(home.path().into());
            let _ = ui.finish(open).await;
            // Settings has just been opened and closed.
            let _slow = ui.app.probe_agent_hooks();
            let slow = ui.app.agent_probes;
            let _ = ui.send(Message::NewSession(Window::Agent("codex"))).await;
            let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
            let window = ui.app.new_session.as_mut().expect("open");
            window.connect("codex");
            window.connected("codex", Ok(()));
            let _latest = ui.app.probe_agent_hooks();
            let latest = ui.app.agent_probes;

            let _ = ui.send(Message::AgentHooks(slow, before())).await;
            assert!(ui.app.new_session.is_some() && ui.shows("Connecting…"));
            let found = if seen { after() } else { before() };
            let _ = ui.send(Message::AgentHooks(latest, found)).await;
            assert_eq!(ui.app.new_session.is_none(), seen, "started");
            assert!(!ui.shows("Connecting…"));
            // One that comes even later is as old.
            let old = if seen { before() } else { after() };
            let _ = ui.send(Message::AgentHooks(slow, old)).await;
            assert_eq!(ui.app.settings_page.agents[0].connected(), seen);
        }
    }

    #[tokio::test]
    async fn an_agent_picked_in_a_menu_is_asked_about_until_it_was_used() {
        use crate::app::agent_roles::Message as Role;

        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        let start = Message::AgentRole(Role::Start(home.path().into(), "codex"));
        let _ = ui.send(start.clone()).await;
        assert!(ui.shows("Connect Codex"), "asked first");
        // Cancelled: the window can start it as it is.
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        let window = ui.app.new_session.take().expect("the window");
        assert_eq!(window.agent(), Some("codex"));

        ui.app.state.last_agent = Some("codex".into());
        let _ = ui.send(start).await;
        assert!(ui.app.dialog.is_none() && ui.app.new_session.is_none());
    }

    #[tokio::test]
    async fn connect_looks_at_the_agents_again_and_says_why_it_cannot() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &[]).await;
        // Installed since gf looked, with settings it cannot read.
        std::fs::write(home.path().join("bin/codex"), "").expect("program");
        let config = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(config.parent().expect("dir")).expect("dir");
        std::fs::write(&config, "broken = [").expect("config");
        let connect = PromptCommand::ConnectAgents;
        let ask = ui.app.run_prompt_command(connect.clone());
        let _ = ui.finish(ask).await;
        assert!(ui.app.dialog.is_none());
        assert!(
            ui.flash().starts_with("Codex: cannot read "),
            "{}",
            ui.flash()
        );

        std::fs::write(&config, "").expect("fixed");
        let ask = ui.app.run_prompt_command(connect);
        let _ = ui.finish(ask).await;
        assert!(ui.shows("Connect AI agents"));
    }

    #[tokio::test]
    async fn an_agent_gf_does_not_find_can_still_be_connected_in_settings() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &[]).await;
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let section = settings_view::Section::Connections;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(section)))
            .await;
        // It may be where gf does not look: Settings still connects it.
        assert!(ui.shows("Codex is not installed") && ui.shows("Connect"));
        assert!(offered(&ui).is_empty());
    }

    #[tokio::test]
    async fn a_question_that_comes_late_is_not_answered_by_enter() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        for (late, by_enter) in [(Duration::ZERO, true), (Duration::from_secs(2), false)] {
            ui.app.dialog = None;
            ui.app.connect_asked = Instant::now().checked_sub(late);
            let _ = ui.app.answer_connect();
            let dialog = ui.app.dialog.as_mut().expect("asked");
            assert_eq!(dialog.enter().is_some(), by_enter, "{late:?}");
        }
    }

    #[tokio::test]
    async fn an_old_hook_of_a_dropped_agent_is_not_offered_an_update() {
        use gf_agent::install::HookState;
        let row = settings_view::AgentRow {
            provider: gf_agent::provider::LEGACY[0],
            hook: Probe::Known(HookState::Broken("gf-agent-hook gemini".into())),
            ..super::super::agent_role_tests::row("codex")
        };
        assert!(row.connected() && !row.incomplete());
    }

    #[tokio::test]
    async fn a_failure_is_told_and_the_banner_stays() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        std::fs::remove_file(home.path().join("gf-agent-hook")).expect("remove");
        ui.click("[ connect ]").await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(ui.flash().starts_with("Codex: "), "{}", ui.flash());
        assert!(!ui.app.connecting_agents);
        assert_eq!(offered(&ui), ["codex"]);

        // Still told after the status line has moved on, until it works.
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let section = settings_view::Section::Connections;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(section)))
            .await;
        assert!(ui.shows("last try failed"));
        std::fs::write(home.path().join("gf-agent-hook"), "hook").expect("shipped");
        let _ = ui
            .send(Message::Settings(settings_view::Message::AgentHook(
                "codex", true,
            )))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(!ui.shows("last try failed"));
    }

    #[tokio::test]
    async fn a_failed_disconnect_stays_told_after_the_agents_are_read_again() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        let _ = ui.app.agent_setup("codex").expect("codex").connect();
        let probe = ui.app.probe_agent_hooks();
        let _ = ui.finish(probe).await;
        let failed = Err("read-only file".to_owned());
        let read = ui.app.agent_hook_applied("codex", false, failed);
        let _ = ui.finish(read).await;
        assert_eq!(ui.app.settings_page.failures.len(), 1);
    }

    #[tokio::test]
    async fn settings_that_cannot_be_read_are_offered_and_explained() {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(config.parent().expect("dir")).expect("dir");
        std::fs::write(&config, "broken = [").expect("config");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        assert_eq!(offered(&ui), ["codex"]);
        ui.click("[ connect ]").await;
        assert!(ui.app.dialog.is_none());
        assert!(ui.flash().contains("cannot read"), "{}", ui.flash());
    }

    #[tokio::test]
    async fn no_banner_without_an_agent_or_once_settings_showed_them() {
        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &[]).await;
        assert!(offered(&ui).is_empty());
        let ask = ui.app.ask_to_connect_agents();
        let _ = ui.finish(ask).await;
        assert!(ui.app.dialog.is_none());
        assert!(ui.flash().contains("no agent"));

        // Seeing the page with none installed tells of none.
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let agents = settings_view::Section::Connections;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(agents)))
            .await;
        assert!(!ui.app.state.agents_seen);

        let home = tempfile::tempdir().expect("home");
        let mut ui = with_installed(home.path(), &["codex"]).await;
        assert_eq!(offered(&ui), ["codex"]);
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let agents = settings_view::Section::Connections;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(agents)))
            .await;
        assert!(offered(&ui).is_empty());
    }
}
