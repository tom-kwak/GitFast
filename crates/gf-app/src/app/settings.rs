//! Routes the settings screen and prompt to the app's shared preferences,
//! and logs in to / out of git servers (ACCOUNTS).

use gf_config::DEFAULT_CLONE_ROOT;
use gf_config::{Corners, Density};
use gf_git::ops::credential::{self, Login};
use gf_hosting::{Account, ProviderKind};
use iced::advanced::widget::operation::focusable;
use iced::{Element, Task};

use gf_core::model::RepoId;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message, OpKind, RemoteOp};
use crate::features::command_log::NoteKind;
use crate::features::dialog::{Dialog, Link, Opt, Suggestion};
use crate::features::settings_view::{self, AccountStatus, Probe, Section, ServerUse};
use crate::hosting::PROVIDERS;
use crate::theme::{self, Tokens};

/// Servers offered in the log-in dialog besides the open tabs' own.
const WELL_KNOWN: [&str; 2] = ["github.com", "gitlab.com"];

/// Server buttons the log-in dialog shows at most under an empty field.
const QUICK_SERVERS: usize = 6;

impl App {
    pub(super) fn toggle_settings(&mut self) -> Task<Message> {
        if self.dialog.is_some()
            || self.picker.is_some()
            || self.switcher.is_some()
            || self.rebase_editor().is_some()
            || self.menu.is_some()
        {
            return Task::none();
        }
        self.settings_open = !self.settings_open;
        self.settings_page.capturing = None;
        self.settings_page.editor_open = false;
        self.settings_page.editor_error = None;
        self.settings_page.search.clear();
        if self.settings_open {
            self.tab_list = None;
            self.undo_list = None;
            self.saw_agents_section();
            let refresh = self.refresh_settings_page(false);
            Task::batch([
                iced::advanced::widget::operate(focusable::unfocus()),
                refresh,
                self.reveal_role(),
            ])
        } else {
            self.tell_unsaved_roles();
            // Back to the window that sent the user here, as things are now.
            self.refresh_new_session();
            self.restore_focus()
        }
    }

    pub(super) fn settings_view<'a>(
        &'a self,
        t: &'a Tokens,
    ) -> Element<'a, settings_view::Message> {
        settings_view::view(
            t,
            settings_view::Props {
                page: &self.settings_page,
                settings: &self.settings,
                system_dark: self.system_dark,
                git: gf_core::git_program().display().to_string(),
                git_missing: self.git_missing,
                offer_helper: crate::platform::CREDENTIAL_HELPER,
                keymap: &self.keymap,
                editor: self.editor_row(),
                jira: self
                    .active_tab()
                    .map(|tab| (tab.name(), self.active_jira())),
                update: self.update_status(),
            },
        )
    }

    pub(super) fn show_settings_section(&mut self, section: Section) -> Task<Message> {
        self.settings_page.section = section;
        self.settings_page.roles.in_list = false;
        self.saw_agents_section();
        self.reveal_role()
    }

    /// Shows the picked role in its list, when that is what comes up.
    fn reveal_role(&self) -> Task<Message> {
        if self.settings_page.shows_roles() {
            self.settings_page.roles.reveal_picked()
        } else {
            Task::none()
        }
    }

    /// Opens Settings at the agents to connect: where the status line's
    /// offer to connect an installed agent CLI leads.
    pub(super) fn connect_agents(&mut self) -> Task<Message> {
        self.open_settings_at(Section::Connections)
    }

    pub(super) fn open_settings_at(&mut self, section: Section) -> Task<Message> {
        let open = if self.settings_open {
            Task::none()
        } else {
            self.toggle_settings()
        };
        if !self.settings_open {
            // A dialog or menu kept it shut.
            return open;
        }
        Task::batch([open, self.show_settings_section(section)])
    }

    /// Once the CONNECTIONS page has been shown the user knows where
    /// agents are connected, so the status line stops offering it.
    pub(super) fn saw_agents_section(&mut self) {
        let page = &self.settings_page;
        // With no agent to show there, the user has not learnt of any: the
        // banner still offers one installed later.
        let any = page.agents.iter().any(|row| row.found);
        if self.settings_open && page.section == Section::Connections && any {
            self.state.see_agents();
        }
    }

    /// Reads again what the settings screen shows from outside gf: the
    /// servers the open tabs use, git's credential helper and whether it
    /// still has each account's token.
    fn refresh_settings_page(&mut self, check_access: bool) -> Task<Message> {
        let (servers, ssh) = self.servers_in_use();
        let roles = self.roles();
        let page = &mut self.settings_page;
        page.roles.set(roles);
        page.probe_generation += 1;
        let generation = page.probe_generation;
        page.servers = servers;
        page.ssh = ssh;
        page.tokens = self
            .settings
            .accounts
            .iter()
            .map(|a| (a.clone(), Probe::Checking))
            .collect();
        // Servers with several accounts, and those with none in gf, where
        // git may have a login from elsewhere (the terminal, another app).
        let accounts = &self.settings.accounts;
        let without_account = page
            .servers
            .iter()
            .filter(|s| {
                !accounts
                    .iter()
                    .any(|a| a.protocol == s.protocol && a.host == s.host)
            })
            .map(|s| (s.protocol.clone(), s.host.clone()));
        page.defaults = shared_servers(accounts)
            .into_iter()
            .chain(without_account)
            .map(|server| (server, Probe::Checking))
            .collect();

        // git's helper can differ per server (`credential.<url>.helper`):
        // asked for each account's and open remote's, else for github.com.
        let mut helper_servers: Vec<(String, String)> = Vec::new();
        let in_use = accounts
            .iter()
            .map(|a| (a.protocol.clone(), a.host.clone()))
            .chain(
                page.servers
                    .iter()
                    .map(|s| (s.protocol.clone(), s.host.clone())),
            );
        for server in in_use {
            if !helper_servers.contains(&server) {
                helper_servers.push(server);
            }
        }
        if helper_servers.is_empty() {
            helper_servers.push(("https".to_owned(), "github.com".to_owned()));
        }
        page.helpers = helper_servers
            .iter()
            .map(|server| (server.clone(), Probe::Checking))
            .collect();
        let helpers: Vec<_> = helper_servers
            .into_iter()
            .map(|server| {
                let runner = self.runner.clone();
                Task::perform(
                    async move {
                        let probe = match credential::credential_helper(
                            &runner, &server.0, &server.1,
                        )
                        .await
                        {
                            Ok(helper) => Probe::Known(helper),
                            Err(e) => Probe::Failed(e.to_string()),
                        };
                        (server, probe)
                    },
                    move |(server, probe)| {
                        Message::SettingsProbed(Probed::Helper(generation, server, probe))
                    },
                )
            })
            .collect();
        let total = self.settings.accounts.len();
        let mut checked = 0;
        let services = &self.settings.services;
        let tokens = self.settings.accounts.iter().cloned().map(|account| {
            let runner = self.runner.clone();
            let hosting = self.hosting_api.clone();
            let url = check_access
                .then(|| {
                    page.server(&account.protocol, &account.host)
                        .map(|server| server.url.clone())
                })
                .flatten();
            let api = check_access
                .then(|| {
                    let kind = PROVIDERS.for_host(services, &account.host);
                    PROVIDERS.user_api(kind, &account.protocol, &account.host)
                })
                .flatten();
            checked += usize::from(url.is_some() || api.is_some());
            Task::perform(
                async move {
                    let probe = match probe_account(
                        &runner,
                        &hosting,
                        api.as_ref(),
                        &account,
                        url.as_deref(),
                    )
                    .await
                    {
                        Ok(status) => Probe::Known(status),
                        Err(error) => Probe::Failed(first_line(&error.to_string())),
                    };
                    (account, probe)
                },
                move |(account, probe)| {
                    Message::SettingsProbed(Probed::Token(generation, account, probe))
                },
            )
        });
        let defaults = page.defaults.iter().map(|((protocol, host), _)| {
            let runner = self.runner.clone();
            let server = (protocol.clone(), host.clone());
            Task::perform(
                async move {
                    let probe = match credential::default_user(&runner, &server.0, &server.1).await
                    {
                        Ok(user) => Probe::Known(user),
                        Err(error) => Probe::Failed(first_line(&error.to_string())),
                    };
                    (server, probe)
                },
                move |(server, probe)| {
                    Message::SettingsProbed(Probed::Default(generation, server, probe))
                },
            )
        });
        let tokens: Vec<_> = tokens.collect();
        let defaults: Vec<_> = defaults.collect();
        let probes = Task::batch(
            helpers
                .into_iter()
                .chain(tokens)
                .chain(defaults)
                .chain([self.probe_agent_hooks()]),
        );
        if check_access {
            probes.chain(Task::done(Message::SettingsProbed(Probed::Refreshed {
                generation,
                checked,
                total,
            })))
        } else {
            probes
        }
    }

    pub(super) fn settings_probed(&mut self, probed: Probed) -> Task<Message> {
        let page = &mut self.settings_page;
        match probed {
            Probed::Helper(generation, server, probe) if generation == page.probe_generation => {
                if let Some(entry) = page.helpers.iter_mut().find(|(s, _)| *s == server) {
                    entry.1 = probe;
                }
            }
            Probed::HelperSet(Ok(helper), then) => {
                page.changing_login = false;
                self.flash(
                    NoteKind::Info,
                    format!("git keeps logins with `{helper}` now"),
                );
                let refresh = if self.settings_open {
                    self.refresh_settings_page(false)
                } else {
                    Task::none()
                };
                let login = match then {
                    Some(login) => self.log_in(&login.values, login.retry, login.service),
                    None => Task::none(),
                };
                return Task::batch([refresh, login]);
            }
            Probed::HelperSet(Err(e), then) => {
                page.changing_login = false;
                let error = format!("could not set git's credential helper: {e}");
                if let Some(login) = then {
                    return self.pending_login_dialog(*login, error);
                }
                self.flash(NoteKind::Error, error);
            }
            Probed::Token(generation, account, probe) if generation == page.probe_generation => {
                if let Some(entry) = page.tokens.iter_mut().find(|(a, _)| *a == account) {
                    entry.1 = probe;
                }
            }
            Probed::Default(generation, server, probe) if generation == page.probe_generation => {
                if let Some(entry) = page.defaults.iter_mut().find(|(s, _)| *s == server) {
                    entry.1 = probe;
                }
            }
            Probed::Refreshed {
                generation,
                checked,
                total,
            } if generation == page.probe_generation => {
                self.flash(NoteKind::Info, refreshed_note(checked, total));
            }
            Probed::Helper(..)
            | Probed::Token(..)
            | Probed::Default(..)
            | Probed::Refreshed { .. } => {}
        }
        Task::none()
    }

    pub(super) fn on_settings(&mut self, message: settings_view::Message) -> Task<Message> {
        use settings_view::Message as M;
        if !self.settings_open || self.dialog.is_some() {
            return Task::none();
        }
        match message {
            M::Section(section) => self.show_settings_section(section),
            M::Search(query) => {
                self.settings_page.search = query;
                // The page follows: the first one found, unless this one is.
                let found = settings_view::search::sections(&self.settings_page.search);
                match found.first() {
                    Some(&first) if !found.contains(&self.settings_page.section) => {
                        self.show_settings_section(first)
                    }
                    _ => Task::none(),
                }
            }
            M::Found(section, name) => {
                if section == Section::Keyboard {
                    name.clone_into(&mut self.settings_page.key_filter);
                }
                self.show_settings_section(section)
            }
            M::KeyFilter(filter) => {
                self.settings_page.key_filter = filter;
                Task::none()
            }
            M::EditJira => self.edit_jira(),
            M::DisableJira => self.disable_jira(),
            M::SetTheme(name) => {
                self.set_theme(name);
                Task::none()
            }
            M::SetCorners(corners) => {
                self.set_corners(corners);
                Task::none()
            }
            M::SetDensity(density) => {
                self.set_density(density);
                Task::none()
            }
            M::FontSize(step) => {
                self.step_font_size(step);
                Task::none()
            }
            M::AddAccount
            | M::RefreshAccounts
            | M::LogInTo(_)
            | M::UpdateToken(_)
            | M::LogOut(_)
            | M::UseHelper(_)
                if self.settings_page.changing_login =>
            {
                Task::none()
            }
            M::AddAccount => self.login_dialog(LoginAsk::default()),
            M::RefreshAccounts => self.refresh_settings_page(true),
            M::LogInTo(server) => self.login_dialog(LoginAsk {
                server: Some(server),
                ..LoginAsk::default()
            }),
            M::UpdateToken(account) if self.settings.accounts.contains(&account) => {
                self.login_dialog(LoginAsk {
                    server: Some(format!("{}://{}", account.protocol, account.host)),
                    user: Some(account.username.clone()),
                    updating: Some(account),
                    ..LoginAsk::default()
                })
            }
            M::LogOut(account) if self.settings.accounts.contains(&account) => {
                self.confirm(Confirm::delete(
                    format!("Remove saved login for {}?", account.username),
                    vec![
                        format!(
                            "Git removes the saved credential for {}.",
                            server_label(&account.protocol, &account.host)
                        ),
                        "This can also affect Git in your terminal. The token stays active on the server."
                            .into(),
                    ],
                    "Remove saved login",
                    Purpose::LogOut(account),
                ))
            }
            M::UpdateToken(_) | M::LogOut(_) => Task::none(),
            M::PickService(host) => self.service_dialog(host),
            M::AdoptLogin(account) => {
                self.flash(
                    NoteKind::Info,
                    format!(
                        "Added {} on {} from git's saved logins",
                        account.username,
                        server_label(&account.protocol, &account.host)
                    ),
                );
                self.settings.remember_account(account.clone());
                self.save_settings();
                let requests = self.accounts_changed(Some(&account));
                Task::batch([requests, self.refresh_settings_page(false)])
            }
            M::UseHelper(helper) => self.helper_dialog(helper, None),
            M::EditGit => self.tool_dialog(Tool::Git),
            m @ (M::ToggleEditors | M::CloseEditors | M::PickEditor(_)) => {
                self.on_editor_setting(m)
            }
            M::EditCloneRoot => self.tool_dialog(Tool::CloneRoot),
            M::EditScrollback => self.tool_dialog(Tool::Scrollback),
            M::ToggleOptionAsMeta => {
                let on = !self.settings.terminal.option_as_meta;
                self.settings.terminal.option_as_meta = on;
                for tab in &mut self.tabs {
                    tab.terminal.set_option_as_meta(on);
                }
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    if on {
                        "terminal: ⌥ is now the Meta key"
                    } else {
                        "terminal: ⌥ types special characters"
                    },
                );
                Task::none()
            }
            M::ToggleNotifications => {
                let on = !self.settings.terminal.notifications;
                self.settings.terminal.notifications = on;
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    if on {
                        "agent notifications are on"
                    } else {
                        "agent notifications are off"
                    },
                );
                Task::none()
            }
            M::AgentHook(key, install) => self.ask_agent_hook(key, install),
            M::Role(message) => self.on_role_setting(message),
            M::ToggleCopyIncluded => {
                let on = !self.settings.worktrees.copy_included;
                self.settings.worktrees.copy_included = on;
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    if on {
                        "new worktrees get a copy of your local files"
                    } else {
                        "local files are no longer copied to new worktrees"
                    },
                );
                Task::none()
            }
            M::ToggleUpdateCheck => {
                let on = !self.settings.updates.check;
                self.settings.updates.check = on;
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    if on {
                        "automatic update checks are on"
                    } else {
                        "automatic update checks are off"
                    },
                );
                if on {
                    return self.check_for_update(false);
                }
                Task::none()
            }
            M::CheckForUpdates => self.check_for_update(true),
            M::ChangeKey(action) => {
                self.settings_page.capturing = Some(action);
                self.settings_page.capture_error = None;
                Task::none()
            }
            M::CancelKey => {
                self.settings_page.capturing = None;
                Task::none()
            }
            M::ResetKey(action) => {
                let result = self.keymap.reset(action);
                self.keys_changed(action, result);
                Task::none()
            }
            M::ResetAllKeys => {
                self.keymap = crate::keymap::Keymap::default();
                self.settings_page.capturing = None;
                self.save_keys();
                self.flash(NoteKind::Info, "all shortcuts are back to default");
                Task::none()
            }
            M::AskAgain(i) => {
                if i < self.settings.confirm.skip.len() {
                    let key = self.settings.confirm.skip.remove(i);
                    self.save_settings();
                    self.flash(
                        NoteKind::Info,
                        format!("asking again before {}", super::confirm_label(&key)),
                    );
                }
                Task::none()
            }
            M::AskAgainAll => {
                let n = self.settings.confirm.skip.len();
                self.settings.confirm.skip.clear();
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    format!("gf asks again for all {n} actions"),
                );
                Task::none()
            }
            M::Close => self.toggle_settings(),
        }
    }

    /// A key press: Settings → Keyboard takes it while waiting for one;
    /// otherwise a ⌘ chord no fixed shortcut has runs the movable one on
    /// it.
    pub(super) fn on_key_press(&mut self, mut k: super::focus::KeyInput) -> Task<Message> {
        if let Some(action) = self.settings_page.capturing
            && self.settings_open
            && self.dialog.is_none()
        {
            if k.shortcut == Some(super::Shortcut::Escape) {
                self.settings_page.capturing = None;
            } else if let Some(chord) = k.chord {
                let result = self.keymap.set(action, chord);
                self.keys_changed(action, result);
            }
            // Nothing else runs while waiting for the key.
            return Task::none();
        }
        if k.shortcut.is_none()
            && let Some(chord) = k.chord
        {
            k.shortcut = self
                .keymap
                .action(chord)
                .map(crate::keymap::Action::shortcut);
        }
        self.on_key_input(k)
    }

    /// After moving `action` (or failing to): saved and shown, or the
    /// reason under it.
    fn keys_changed(&mut self, action: crate::keymap::Action, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.settings_page.capturing = None;
                self.settings_page.capture_error = None;
                self.save_keys();
                // Written with the default key, drawn with the new one.
                self.flash(
                    NoteKind::Info,
                    format!("{}: {}", action.title(), action.default_chord().label()),
                );
            }
            Err(e) if self.settings_page.capturing == Some(action) => {
                self.settings_page.capture_error = Some(e);
            }
            Err(e) => self.flash(NoteKind::Error, e),
        }
    }

    fn save_keys(&mut self) {
        self.settings.keys = self.keymap.to_settings();
        crate::keymap::install(&self.keymap);
        self.save_settings();
    }

    fn step_font_size(&mut self, step: i8) {
        let size = self
            .settings
            .appearance
            .font_size
            .saturating_add_signed(step.into());
        let size = size.clamp(
            *settings_view::FONT_SIZES.start(),
            *settings_view::FONT_SIZES.end(),
        );
        self.settings.appearance.font_size = size;
        self.retheme();
        self.flash(NoteKind::Info, format!("text size: {size} pt"));
        self.save_settings();
    }

    fn set_corners(&mut self, corners: Corners) {
        self.settings.appearance.corners = Some(corners);
        self.retheme();
        let name = match corners {
            Corners::Rounded => "rounded",
            Corners::Square => "square",
        };
        self.flash(NoteKind::Info, format!("corners: {name}"));
        self.save_settings();
    }

    fn set_density(&mut self, density: Density) {
        self.settings.appearance.density = density;
        self.retheme();
        let name = match density {
            Density::Comfortable => "comfortable",
            Density::Compact => "compact",
        };
        self.flash(NoteKind::Info, format!("density: {name}"));
        self.save_settings();
    }

    /// Asks for a TOOLS setting's new value.
    fn tool_dialog(&mut self, tool: Tool) -> Task<Message> {
        self.tool_dialog_with(tool, None, None)
    }

    /// [`Self::tool_dialog`] holding `typed` instead of the saved value,
    /// with `error` saying why it was not saved.
    fn tool_dialog_with(
        &mut self,
        tool: Tool,
        typed: Option<String>,
        error: Option<String>,
    ) -> Task<Message> {
        let (title, body, label, value, placeholder) = match tool {
            Tool::Git => (
                "Git gf uses",
                "Where the Git program is. Leave it empty to use the one found on your \
                 computer. A change takes effect after you restart gf.",
                "path",
                self.settings
                    .git
                    .executable
                    .as_deref()
                    .map(crate::widgets::format::tilde)
                    .unwrap_or_default(),
                crate::platform::GIT_PATH_EXAMPLE,
            ),
            Tool::Editor => return self.editor_command_dialog(typed, error),
            Tool::EditorPath => return self.editor_path_dialog(typed, error),
            Tool::CloneRoot => (
                "Folder for cloned repositories",
                "Where cloned repositories are saved. Leave it empty to use ~/gf-workspace.",
                "folder",
                self.settings
                    .repos
                    .clone_root
                    .as_deref()
                    .map(crate::widgets::format::tilde)
                    .unwrap_or_default(),
                DEFAULT_CLONE_ROOT,
            ),
            Tool::Scrollback => (
                "Terminal history",
                "How many lines each terminal keeps to scroll back through. Open \
                 terminals change at once; fewer lines drop the oldest.",
                "lines",
                self.settings.terminal.scrollback_lines().to_string(),
                "1000",
            ),
        };
        let mut dialog = Dialog::confirm(title, vec![body.into()], "Save", Purpose::SetTool(tool))
            .field(label, typed.unwrap_or(value), placeholder);
        dialog.error = error;
        self.open_dialog(dialog)
    }

    pub(super) fn set_tool(&mut self, tool: Tool, value: &str) -> Task<Message> {
        let value = value.trim();
        let text = match tool {
            Tool::Git if value.is_empty() => {
                self.settings.git.executable = None;
                "after a restart gf uses the Git found on your computer".to_owned()
            }
            // Saved only once it is seen to run (`git_program_checked`).
            Tool::Git => {
                let program = crate::widgets::format::expand_tilde(value);
                let typed = value.to_owned();
                return Task::perform(
                    async move {
                        let check = program.clone();
                        let version = tokio::task::spawn_blocking(move || {
                            gf_core::tool_path::git_version_of(&check)
                        })
                        .await
                        .ok()
                        .flatten();
                        (program, typed, version)
                    },
                    |(program, typed, version)| Message::GitProgramChecked(program, typed, version),
                );
            }
            Tool::EditorPath => return self.set_editor_path(value),
            Tool::Editor => {
                self.settings.editor.app = value.to_owned();
                self.settings.editor.path = None;
                self.editor_summary()
            }
            Tool::CloneRoot => {
                self.settings.repos.clone_root =
                    (!value.is_empty()).then(|| crate::widgets::format::expand_tilde(value));
                let root = self.settings.repos.clone_root.as_deref().map_or_else(
                    || DEFAULT_CLONE_ROOT.to_owned(),
                    crate::widgets::format::tilde,
                );
                format!("cloned repositories are saved in {root}")
            }
            Tool::Scrollback => {
                let Some(lines) = scrollback_lines(value) else {
                    return Task::none();
                };
                self.settings.terminal.scrollback = lines;
                for tab in &mut self.tabs {
                    tab.terminal.set_scrollback(lines);
                }
                format!("terminal history: {lines} lines")
            }
        };
        self.save_settings();
        self.flash(NoteKind::Info, text);
        Task::none()
    }

    /// A git program typed in Settings → Git was tried: saved when it
    /// ran (`version`), else asked for again with the reason.
    pub(super) fn git_program_checked(
        &mut self,
        program: std::path::PathBuf,
        typed: String,
        version: Option<String>,
    ) -> Task<Message> {
        let shown = crate::widgets::format::tilde(&program);
        let Some(version) = version else {
            return self.tool_dialog_with(
                Tool::Git,
                Some(typed),
                Some(format!("{shown} is not a working Git program")),
            );
        };
        self.settings.git.executable = Some(program);
        self.save_settings();
        self.flash(
            NoteKind::Info,
            format!("{version} at {shown} — restart gf to use it"),
        );
        Task::none()
    }

    /// Asks before making git keep logins with `helper`; `then`: the
    /// login that failed for want of one, made once it is set.
    fn helper_dialog(&mut self, helper: &str, then: Option<Box<PendingLogin>>) -> Task<Message> {
        let mut body = vec![
            format!("Runs `git config --global credential.helper {helper}`."),
            "Git will then remember your logins, both in gf and in the terminal.".into(),
        ];
        if then.is_some() {
            body.insert(
                0,
                "Git is not set up to save logins, so this one could not be kept.".into(),
            );
        }
        let label = if then.is_some() {
            format!("Use {helper} and log in")
        } else {
            format!("Use {helper}")
        };
        self.confirm(
            Confirm::change(
                "credential-helper",
                "Let Git save your logins?",
                body,
                label,
                Purpose::UseCredentialHelper {
                    helper: helper.to_owned(),
                    then,
                },
            )
            .always(),
        )
    }

    pub(super) fn use_credential_helper(
        &mut self,
        helper: String,
        then: Option<Box<PendingLogin>>,
    ) -> Task<Message> {
        self.settings_page.changing_login = true;
        let runner = self.runner.clone();
        Task::perform(
            async move {
                credential::set_credential_helper(&runner, &helper)
                    .await
                    .map(|()| helper)
                    .map_err(|e| e.to_string())
            },
            move |result| Message::SettingsProbed(Probed::HelperSet(result, then.clone())),
        )
    }

    /// The log-in dialog again for a login not made, with `error`.
    pub(super) fn pending_login_dialog(
        &mut self,
        login: PendingLogin,
        error: String,
    ) -> Task<Message> {
        let value = |i: usize| login.values.get(i).cloned().unwrap_or_default();
        self.login_dialog(LoginAsk {
            server: Some(value(0)),
            user: Some(value(1)),
            error: Some(error),
            service: login.service,
            retry: login.retry,
            ..LoginAsk::default()
        })
    }

    /// The log-in dialog: server (offered from the open tabs' HTTPS
    /// remotes and the big services), user name, token. `ask` presets it:
    /// after a failed attempt, or for a push/pull/fetch the server refused
    /// (then run again once logged in).
    pub(super) fn login_dialog(&mut self, ask: LoginAsk) -> Task<Message> {
        if self.settings_page.changing_login {
            return Task::none();
        }
        let mut servers = self.remote_servers();
        // Prefer the active tab's server when adding an account.
        let server = ask.server.clone().unwrap_or_else(|| {
            servers
                .iter()
                .find(|s| s.hint.starts_with("this tab"))
                .map(|s| s.value.clone())
                .unwrap_or_default()
        });
        for host in WELL_KNOWN {
            let url = format!("https://{host}");
            if servers.iter().any(|s| s.value == url) {
                continue;
            }
            servers.push(Suggestion::new(url, PROVIDERS.guess(host).name()));
        }
        let servers_len = servers.len();
        let known = login_server(&server);
        let user =
            ask.user
                .or_else(|| {
                    let (protocol, host) = known.as_ref()?;
                    ask.reason.as_ref()?;
                    let mut users =
                        self.settings.accounts.iter().filter(|account| {
                            account.protocol == *protocol && account.host == *host
                        });
                    let account = users.next()?;
                    users.next().is_none().then(|| account.username.clone())
                })
                .unwrap_or_default();
        let body = ask.reason.into_iter().collect();
        let provider = ask
            .service
            .unwrap_or_else(|| self.service_of(known.as_ref()));
        let confirm = match &ask.retry {
            Some(retry) => format!(
                "Log in and {}",
                crate::widgets::format::truncate(&retry.label, 40)
            ),
            None if ask.updating.is_some() => "Save token".to_owned(),
            None => "Save login".to_owned(),
        };
        // The first field still empty takes the typing.
        let first_empty = [server.is_empty(), user.is_empty()]
            .iter()
            .position(|empty| *empty)
            .unwrap_or(2);
        let mut dialog = Dialog::confirm(
            if ask.updating.is_some() {
                "Update Git token"
            } else {
                "Log in to a Git server"
            },
            body,
            confirm,
            Purpose::LogIn {
                retry: ask.retry.clone(),
                updating: ask.updating.clone(),
                service: None,
            },
        )
        .field(
            "Server URL",
            server,
            "github.com or https://git.example.com",
        )
        .suggest(servers, "")
        // The open tabs' servers, then the big services: all as buttons.
        .quick_suggestions(servers_len.min(QUICK_SERVERS))
        .field("Username", user, user_placeholder(known.as_ref(), provider))
        .field("Access token", "", "")
        .secret();
        dialog.set_options_after_field(0, service_row(known.as_ref(), provider));
        if let Some(server) = known.as_ref() {
            dialog = dialog.link(token_link(server, provider));
        }
        dialog.error = ask.error;
        let task = self.open_dialog(dialog);
        match first_empty {
            0 => task,
            i => crate::features::dialog::field_id(i).map_or(task, iced::widget::operation::focus),
        }
    }

    /// The hosting service of a server: picked for its host in the
    /// settings, else guessed from the name. `Other` for no server.
    pub(super) fn service_of(&self, server: Option<&(String, String)>) -> ProviderKind {
        server.map_or(ProviderKind::Other, |(_, host)| {
            PROVIDERS.for_host(&self.settings.services, host)
        })
    }

    /// Keeps the log-in dialog in step after one of its messages: a
    /// server typed in picks its service again, and the token line follows
    /// the server and the service. `server_before` is the server field's
    /// value before the message.
    pub(super) fn sync_login_dialog(&mut self, server_before: Option<&str>) {
        let Some(server) = self
            .dialog
            .as_ref()
            .filter(|d| matches!(d.purpose, Purpose::LogIn { .. }))
            .and_then(|d| d.fields.first())
            .map(|f| f.value.clone())
        else {
            return;
        };
        let known = login_server(&server);
        let origin_changed = server_before.and_then(login_server) != known;
        let guessed = self.service_of(known.as_ref());
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if origin_changed {
            dialog.fields[2].value.clear();
            dialog.set_options_after_field(0, service_row(known.as_ref(), guessed));
        }
        // A pick holds while the other fields are typed in.
        let provider = dialog
            .choice
            .as_ref()
            .and_then(|c| ProviderKind::ALL.get(c.selected).copied())
            .unwrap_or(guessed);
        dialog.link = known.as_ref().map(|server| token_link(server, provider));
        dialog.fields[1].placeholder = user_placeholder(known.as_ref(), provider).to_owned();
    }

    /// Saves the service picked for `server`'s host; one the name already
    /// tells is not kept, so the guess applies again.
    pub(super) fn remember_service(&mut self, server: &str, picked: Option<ProviderKind>) {
        let (Some((_, host)), Some(picked)) = (credential::server_of(server), picked) else {
            return;
        };
        let keep = (picked != PROVIDERS.guess(&host)).then(|| picked.key());
        if self.settings.services.get(&host).map(String::as_str) != keep {
            self.settings.set_service(&host, keep);
            self.save_settings();
        }
    }

    /// Asks which hosting service `host` is (its tag on the settings
    /// screen was clicked).
    pub(super) fn service_dialog(&mut self, host: String) -> Task<Message> {
        let current = PROVIDERS.for_host(&self.settings.services, &host);
        let options = ProviderKind::ALL
            .iter()
            .map(|p| Opt::new(p.name()))
            .collect();
        let dialog = Dialog::confirm(
            format!("Which service is {host}?"),
            vec![
                "gf guesses it from the name. It decides which page makes tokens \
                 and what the log-in asks for."
                    .into(),
            ],
            "Save",
            Purpose::SetService {
                host,
                service: None,
            },
        )
        .options_in_a_row("service", options, service_index(current));
        self.open_dialog(dialog)
    }

    pub(super) fn set_service(
        &mut self,
        host: &str,
        service: Option<ProviderKind>,
    ) -> Task<Message> {
        if let Some(service) = service {
            self.remember_service(host, Some(service));
            self.flash(NoteKind::Info, format!("{host} is {}", service.name()));
            return self.accounts_changed(None);
        }
        Task::none()
    }

    pub(super) fn open_url(&mut self, url: &str) -> Task<Message> {
        if let Err(e) = crate::platform::open_url(url) {
            self.flash(NoteKind::Error, format!("could not open {url}: {e}"));
        }
        Task::none()
    }

    /// An operation failed because `error`'s server wants a login: ask
    /// for one, then run `retry` (the same operation) again, if given.
    pub(super) fn ask_login_for(
        &mut self,
        label: &str,
        error: &str,
        retry: Option<Retry>,
    ) -> Task<Message> {
        // Never replaces a question already asked.
        if self.dialog.is_some() || self.code_dialog.is_some() || self.rebase_editor().is_some() {
            return Task::none();
        }
        if self.settings_page.changing_login {
            return self.show_failure(label, error);
        }
        let server = crate::git_actions::auth_server(error);
        let reason = match &server {
            Some(s) => format!("{} failed: {s} wants a login.", label),
            None => format!("{label} failed: the server wants a login."),
        };
        self.login_dialog(LoginAsk {
            server,
            reason: Some(reason),
            retry: retry.map(Box::new),
            ..LoginAsk::default()
        })
    }

    /// HTTP(S) servers of the open tabs' remotes, the active tab's first.
    fn remote_servers(&self) -> Vec<Suggestion> {
        let mut found: Vec<Suggestion> = Vec::new();
        let tabs = self
            .active_tab()
            .into_iter()
            .chain(self.tabs.iter())
            .enumerate();
        for (i, tab) in tabs {
            let Some(snapshot) = tab.snapshot.as_ref() else {
                continue;
            };
            for remote in &snapshot.remotes {
                let urls = [Some(remote.fetch_url.as_str()), remote.push_url.as_deref()];
                // Only real URLs: a bare word in a remote is a local path.
                let servers = urls.into_iter().flatten().filter_map(url_server);
                for (protocol, host) in servers {
                    let value = format!("{protocol}://{host}");
                    if found.iter().any(|s| s.value == value) {
                        continue;
                    }
                    let hint = if i == 0 {
                        format!("this tab · {}", remote.name)
                    } else {
                        format!("{} · {}", tab.name(), remote.name)
                    };
                    found.push(Suggestion::new(value, hint));
                }
            }
        }
        found
    }

    /// The servers the open tabs' remotes point at, the active tab's
    /// first: HTTP(S) ones and SSH ones.
    fn servers_in_use(&self) -> (Vec<ServerUse>, Vec<ServerUse>) {
        let mut http: Vec<ServerUse> = Vec::new();
        let mut ssh: Vec<ServerUse> = Vec::new();
        let active = self.active_tab().map(|tab| tab.repo.cwd().to_path_buf());
        let tabs = self.active_tab().into_iter().chain(
            self.tabs
                .iter()
                .filter(|tab| Some(tab.repo.cwd()) != active.as_deref()),
        );
        for tab in tabs {
            let Some(snapshot) = tab.snapshot.as_ref() else {
                continue;
            };
            let common_dir = tab.repo.common_dir();
            let name = if common_dir.ends_with(".git") {
                common_dir
                    .parent()
                    .and_then(std::path::Path::file_name)
                    .map_or_else(|| tab.name(), |name| name.to_string_lossy().into_owned())
            } else {
                tab.name()
            };
            for remote in &snapshot.remotes {
                let urls = [Some(remote.fetch_url.as_str()), remote.push_url.as_deref()];
                for url in urls.into_iter().flatten() {
                    let (list, protocol, host) = if url.contains("://")
                        && let Some((protocol, host)) = credential::server_of(url)
                    {
                        (&mut http, protocol, host)
                    } else if let Some(host) = ssh_host(url) {
                        (&mut ssh, "ssh".to_owned(), host)
                    } else {
                        continue;
                    };
                    let index = match list
                        .iter()
                        .position(|s| s.protocol == protocol && s.host == host)
                    {
                        Some(index) => index,
                        None => {
                            list.push(ServerUse {
                                protocol,
                                host,
                                url: without_user(url),
                                repositories: Default::default(),
                            });
                            list.len() - 1
                        }
                    };
                    list[index].repositories.add(common_dir, &name);
                }
            }
        }
        (http, ssh)
    }

    pub(super) fn log_in(
        &mut self,
        values: &[String],
        retry: Option<Box<Retry>>,
        service: Option<ProviderKind>,
    ) -> Task<Message> {
        let Some((protocol, host)) = values.first().and_then(|v| login_server(v)) else {
            return Task::none();
        };
        let value = |i: usize| values.get(i).cloned().unwrap_or_default();
        let account = Account {
            protocol: protocol.clone(),
            host: host.clone(),
            username: value(1),
        };
        // Checked before anything is replaced: against the URL the refused
        // operation used (a clone's), else a repository of the open tabs
        // on that server.
        let check_url = retry
            .as_deref()
            .and_then(|retry| retry_url(retry, &protocol, &host))
            .or_else(|| {
                self.servers_in_use()
                    .0
                    .into_iter()
                    .find(|s| s.protocol == protocol && s.host == host)
                    .map(|s| s.url)
            });
        let login = Login {
            protocol,
            host,
            username: value(1),
            token: value(2),
        };
        let api = service.and_then(|kind| PROVIDERS.user_api(kind, &login.protocol, &login.host));
        // Kept to try again once git has a helper to keep it in.
        let pending = PendingLogin {
            values: values.to_vec(),
            retry: retry.clone(),
            service,
        };
        let hosting = self.hosting_api.clone();
        let runner = self.runner.clone();
        self.settings_page.changing_login = true;
        Task::perform(
            async move { save_and_check(&runner, &hosting, api.as_ref(), login, check_url).await },
            move |result| {
                let no_helper = matches!(&result, Err(e) if e == credential::NO_HELPER);
                Message::LoggedIn(Box::new(LoggedIn {
                    account: account.clone(),
                    result,
                    retry: retry.clone(),
                    service,
                    pending: no_helper.then(|| Box::new(pending.clone())),
                }))
            },
        )
    }

    pub(super) fn logged_in(&mut self, done: LoggedIn) -> Task<Message> {
        let LoggedIn {
            account,
            result,
            retry,
            service,
            pending,
        } = done;
        // No helper to keep it in: offer this platform's, then log in.
        if let (Some(pending), Some((helper, _))) = (pending, crate::platform::CREDENTIAL_HELPER) {
            self.settings_page.changing_login = false;
            return self.helper_dialog(helper, Some(pending));
        }
        self.settings_page.changing_login = false;
        match result {
            Ok(saved) => {
                let LoginSaved {
                    check,
                    username,
                    missing_scope,
                } = saved;
                let account = Account {
                    username,
                    ..account
                };
                let server = format!("{}://{}", account.protocol, account.host);
                self.remember_service(&server, service);
                let (kind, text) = login_note(&account, &check, missing_scope);
                self.flash(kind, text);
                self.settings.remember_account(account.clone());
                self.save_settings();
                let requests = self.accounts_changed(Some(&account));
                let refresh = if self.settings_open {
                    self.refresh_settings_page(false)
                } else {
                    Task::none()
                };
                let again = match retry {
                    Some(retry) => self.run_purpose(retry.purpose, retry.values, Vec::new()),
                    None => Task::none(),
                };
                Task::batch([refresh, again, requests])
            }
            Err(error) => self.login_dialog(LoginAsk {
                updating: (retry.is_none() && self.settings.accounts.contains(&account))
                    .then(|| account.clone()),
                server: Some(format!("{}://{}", account.protocol, account.host)),
                user: Some(account.username),
                error: Some(error),
                service,
                retry,
                ..LoginAsk::default()
            }),
        }
    }

    pub(super) fn log_out(&mut self, account: Account) -> Task<Message> {
        self.settings_page.changing_login = true;
        let runner = self.runner.clone();
        let (protocol, host, user) = (
            account.protocol.clone(),
            account.host.clone(),
            account.username.clone(),
        );
        Task::perform(
            async move {
                credential::forget_login(&runner, &protocol, &host, &user)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Message::LoggedOut(account.clone(), result),
        )
    }

    pub(super) fn logged_out(
        &mut self,
        account: Account,
        result: Result<(), String>,
    ) -> Task<Message> {
        self.settings_page.changing_login = false;
        match result {
            Ok(()) => {
                self.settings.accounts.retain(|a| *a != account);
                self.settings_page.tokens.retain(|(a, _)| *a != account);
                self.save_settings();
                self.flash(
                    NoteKind::Info,
                    format!(
                        "Removed saved login for {} on {}",
                        account.username, account.host
                    ),
                );
                self.git_logins.retain(|s, _| s.host != account.host);
                let requests = self.accounts_changed(None);
                if self.settings_open {
                    return Task::batch([requests, self.refresh_settings_page(false)]);
                }
                return requests;
            }
            Err(error) => self.flash(
                NoteKind::Error,
                format!(
                    "Could not remove the saved login for {} on {}: {error}",
                    account.username, account.host
                ),
            ),
        }
        Task::none()
    }

    pub(super) fn cycle_theme(&mut self, backwards: bool) {
        let choices = theme::CHOICES;
        let current = choices
            .iter()
            .position(|choice| choice.key == self.settings.appearance.theme);
        let step = if backwards { choices.len() - 1 } else { 1 };
        let next = current.map_or(0, |index| (index + step) % choices.len());
        self.set_theme(choices[next].key);
    }

    pub(super) fn set_theme(&mut self, name: &str) {
        self.settings.appearance.theme = name.to_owned();
        self.retheme();
        let label = theme::label(name);
        let note = if theme::follows_system(name) {
            format!("theme: {label} ({} now)", theme::label(self.tokens.name))
        } else {
            format!("theme: {label}")
        };
        self.flash(NoteKind::Info, note);
        self.save_settings();
    }

    /// Redraws a system-following theme when the OS changes appearance.
    pub(super) fn system_theme(&mut self, mode: iced::theme::Mode) {
        let dark = mode != iced::theme::Mode::Light;
        if dark != self.system_dark {
            self.system_dark = dark;
            self.retheme();
        }
    }

    /// Draws the chosen theme.
    fn retheme(&mut self) {
        let appearance = &self.settings.appearance;
        let tokens = theme::themed(&appearance.theme, appearance, self.system_dark);
        if tokens == self.tokens {
            return;
        }
        for tab in &mut self.tabs {
            tab.terminal.restyle(&tokens, &self.tokens);
        }
        self.tokens = tokens;
    }
}

/// Whether the account's token is saved and, with `url` (a repository on
/// its server) or `api` (its service's), still accepted.
async fn probe_account(
    runner: &gf_git::GitRunner,
    hosting: &crate::hosting::HostingApi,
    api: Option<&gf_hosting::UserApi>,
    account: &Account,
    url: Option<&str>,
) -> gf_core::Result<AccountStatus> {
    let Some(login) =
        credential::saved_login(runner, &account.protocol, &account.host, &account.username)
            .await?
    else {
        return Ok(AccountStatus::Missing);
    };
    if let Some(url) = url {
        match credential::check_remote_access(runner, url, &login).await {
            Ok(true) => return Ok(AccountStatus::Verified),
            // A public repository: the API may still tell.
            Ok(false) => {}
            Err(error) if crate::git_actions::needs_login(&error.to_string()) => {
                return Ok(AccountStatus::Rejected);
            }
            Err(error) if api.is_none() => return Err(error),
            Err(_) => {}
        }
    }
    let Some(api) = api else {
        return Ok(AccountStatus::Saved);
    };
    Ok(match hosting.token_owner(api, &login.token).await {
        Ok(_) => AccountStatus::Accepted,
        Err(gf_hosting::ApiError::Refused) => AccountStatus::Rejected,
        Err(gf_hosting::ApiError::Unavailable(_)) => AccountStatus::Saved,
    })
}

/// Checks the candidate before replacing anything in Git's credential
/// helper: with the service's API (`api`), which also names the user when
/// none was typed, then by reading `check_url`.
async fn save_and_check(
    runner: &gf_git::GitRunner,
    hosting: &crate::hosting::HostingApi,
    api: Option<&gf_hosting::UserApi>,
    mut login: Login,
    check_url: Option<String>,
) -> Result<LoginSaved, String> {
    let owner = match api {
        None => None,
        Some(api) => match hosting.token_owner(api, &login.token).await {
            Ok(owner) => Some(owner),
            Err(gf_hosting::ApiError::Refused) => {
                return Err(format!(
                    "{} refused this token. Check it and try again.",
                    login.host
                ));
            }
            Err(gf_hosting::ApiError::Unavailable(why)) if login.username.is_empty() => {
                return Err(format!(
                    "Could not ask {} whose token it is ({why}). Enter the user name.",
                    login.host
                ));
            }
            Err(gf_hosting::ApiError::Unavailable(_)) => None,
        },
    };
    // The token is someone else's: an account named after the typed user
    // would say who is logged in wrongly.
    if let Some(owner) = owner.as_ref().and_then(|owner| owner.user.as_deref())
        && !login.username.is_empty()
        && !owner.eq_ignore_ascii_case(&login.username)
    {
        let or_empty = if api.is_some_and(|api| api.fills_user) {
            ", or leave it empty"
        } else {
            ""
        };
        return Err(format!(
            "This token belongs to {owner} on {}, not {}. Enter {owner} as the user name{or_empty}.",
            login.host, login.username
        ));
    }
    if login.username.is_empty() {
        match owner.as_ref().and_then(|owner| owner.user.clone()) {
            Some(user) => login.username = user,
            None => return Err("Enter the user name.".into()),
        }
    }
    let login = &login;
    let check = match check_url {
        None => LoginCheck::NotChecked,
        Some(url) => match credential::check_remote_access(runner, &url, login).await {
            Ok(true) => LoginCheck::Verified,
            Ok(false) => LoginCheck::Reachable,
            Err(e) => {
                let e = e.to_string();
                if crate::git_actions::needs_login(&e) {
                    return Err(format!(
                        "{} refused this user name and token. Check both and try again.",
                        login.host
                    ));
                }
                LoginCheck::Unreachable(first_line(&e))
            }
        },
    };
    // The service vouched for the token where no repository read did.
    let check = match check {
        LoginCheck::NotChecked | LoginCheck::Reachable if owner.is_some() => LoginCheck::Accepted,
        check => check,
    };
    credential::store_login(runner, login)
        .await
        .map_err(|e| e.to_string())?;
    Ok(LoginSaved {
        check,
        username: login.username.clone(),
        missing_scope: owner.and_then(|owner| owner.missing_scope),
    })
}

/// What a saved login is said as: one line that fits the status bar for
/// a usual `user@host` (a longer one shows whole on hover), and how it went.
fn login_note(
    account: &Account,
    check: &LoginCheck,
    missing_scope: Option<&str>,
) -> (NoteKind, String) {
    let who = format!(
        "{}@{}",
        account.username,
        server_label(&account.protocol, &account.host)
    );
    if let Some(scope) = missing_scope {
        return (
            NoteKind::Error,
            format!("⚠ saved {who}: token lacks `{scope}` scope"),
        );
    }
    match check {
        LoginCheck::Verified | LoginCheck::Accepted => {
            (NoteKind::Info, format!("✓ logged in as {who}"))
        }
        // A public repository answers without asking for the token, so it
        // says nothing about the token.
        LoginCheck::Reachable => (
            NoteKind::Info,
            format!("saved {who}; unverified: public repo"),
        ),
        LoginCheck::NotChecked => (NoteKind::Info, format!("saved {who}; unverified")),
        LoginCheck::Unreachable(e) => (
            NoteKind::Error,
            format!("saved {who}; could not check it: {e}"),
        ),
    }
}

/// Servers (protocol, host) with more than one account, in account order.
fn shared_servers(accounts: &[Account]) -> Vec<(String, String)> {
    let mut shared: Vec<(String, String)> = Vec::new();
    for (i, a) in accounts.iter().enumerate() {
        let server = (a.protocol.clone(), a.host.clone());
        let again = accounts[i + 1..]
            .iter()
            .any(|b| b.protocol == a.protocol && b.host == a.host);
        if again && !shared.contains(&server) {
            shared.push(server);
        }
    }
    shared
}

/// What an explicit refresh of the accounts established.
fn refreshed_note(checked: usize, total: usize) -> String {
    match (checked, total) {
        (_, 0) => "↻ no accounts to check".to_owned(),
        (0, _) => {
            "↻ saved tokens found; no open repository or service API to check them with".to_owned()
        }
        (c, t) if c == t => "↻ accounts checked".to_owned(),
        (c, t) => format!(
            "↻ {c} of {t} accounts checked; the others have no open repository or service API \
             to check with"
        ),
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// `https://me@host/x` → `https://host/x`: git asks the helper for the
/// saved login instead of for `me`'s.
fn without_user(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let authority_end = rest.find('/').unwrap_or(rest.len());
            match rest[..authority_end].rsplit_once('@') {
                Some((_, host)) => format!("{scheme}://{host}{}", &rest[authority_end..]),
                None => url.to_owned(),
            }
        }
        None => url.to_owned(),
    }
}

/// The host of an SSH remote: `git@github.com:a/b.git`,
/// `ssh://git@host:22/a.git`. `None` for local paths and other URLs.
fn ssh_host(url: &str) -> Option<String> {
    let url = url.trim();
    let host = if let Some(rest) = url.strip_prefix("ssh://") {
        let authority = rest.split('/').next().unwrap_or_default();
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        host.split(':').next().unwrap_or_default()
    } else if url.contains("://") {
        return None;
    } else {
        // scp-like `user@host:path`; `C:\x` and `./a:b` are paths.
        let (before, _) = url.split_once(':')?;
        if before.contains(['/', '\\']) || before.len() < 2 {
            return None;
        }
        before.rsplit_once('@').map_or(before, |(_, h)| h)
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// What the settings screen read in the background.
#[derive(Debug, Clone)]
pub enum Probed {
    /// git's credential helper for a server.
    Helper(u64, (String, String), Probe<Option<String>>),
    Token(u64, Account, Probe<AccountStatus>),
    /// The user git hands out on a server shared by several accounts.
    Default(u64, (String, String), Probe<Option<String>>),
    /// All probes from an explicit refresh have completed; `checked` of
    /// the `total` accounts had an open repository to read with.
    Refreshed {
        generation: u64,
        checked: usize,
        total: usize,
    },
    /// `credential.helper` was set (to the value), or not; then the
    /// login waiting for it, if any.
    HelperSet(Result<String, String>, Option<Box<PendingLogin>>),
}

/// A login attempt's outcome, for [`App::logged_in`].
#[derive(Debug, Clone)]
pub struct LoggedIn {
    pub account: Account,
    /// What was saved; `Err`: refused, nothing saved.
    pub result: Result<LoginSaved, String>,
    pub retry: Option<Box<Retry>>,
    /// The service picked in the dialog, kept for the host once saved.
    pub service: Option<ProviderKind>,
    /// The login as typed, when git had no helper to keep it in.
    pub pending: Option<Box<PendingLogin>>,
}

/// A login to make again: the dialog's values (server, user, token).
#[derive(Clone)]
pub struct PendingLogin {
    pub values: Vec<String>,
    pub retry: Option<Box<Retry>>,
    pub service: Option<ProviderKind>,
}

impl std::fmt::Debug for PendingLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The token never shows.
        f.debug_struct("PendingLogin")
            .field("values", &self.values.iter().take(2).collect::<Vec<_>>())
            .field("retry", &self.retry)
            .field("service", &self.service)
            .finish()
    }
}

/// A saved login.
#[derive(Debug, Clone)]
pub struct LoginSaved {
    pub check: LoginCheck,
    /// As typed, or as the service named it.
    pub username: String,
    /// A scope the token lacks for Git, if the service said.
    pub missing_scope: Option<&'static str>,
}

/// The result of trying to read a remote before saving a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginCheck {
    /// Git approved the token after an authenticated read.
    Verified,
    /// The service's API accepted the token; no repository was read with it.
    Accepted,
    /// A remote returned its refs. It might be public.
    Reachable,
    /// No URL on that server to read: no open repository and none in the
    /// operation to run again.
    NotChecked,
    /// The server could not be reached (the error's last line).
    Unreachable(String),
}

/// A TOOLS setting (Settings → Git).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// The git executable (`git.executable`).
    Git,
    Editor,
    /// Where the chosen editor is (`editor.path`).
    EditorPath,
    CloneRoot,
    /// Lines of scrollback each shell keeps (`terminal.scrollback`).
    Scrollback,
}

/// What a TOOLS value lacks, if anything.
pub(super) fn check_tool(tool: Tool, value: &str) -> Option<String> {
    match tool {
        Tool::Editor if value.trim().is_empty() => Some("enter a command".into()),
        Tool::CloneRoot | Tool::Git | Tool::EditorPath
            if !value.trim().is_empty()
                && !crate::widgets::format::expand_tilde(value.trim()).is_absolute() =>
        {
            Some("enter an absolute path or a path starting with ~/".into())
        }
        Tool::Scrollback if scrollback_lines(value).is_none() => {
            let range = gf_config::SCROLLBACK_RANGE;
            Some(format!(
                "enter a number of lines from {} to {}",
                range.start(),
                range.end()
            ))
        }
        _ => None,
    }
}

/// A typed scrollback (`5000`, `5,000`), if it is a number in range.
pub(super) fn scrollback_lines(value: &str) -> Option<usize> {
    let digits: String = value
        .chars()
        .filter(|c| !matches!(c, ',' | '_' | ' '))
        .collect();
    digits
        .parse()
        .ok()
        .filter(|n| gf_config::SCROLLBACK_RANGE.contains(n))
}

/// Presets for [`App::login_dialog`].
#[derive(Debug, Default)]
pub(super) struct LoginAsk {
    pub server: Option<String>,
    pub user: Option<String>,
    /// The existing account whose token is being replaced.
    pub updating: Option<Account>,
    /// Why it is asked (said first).
    pub reason: Option<String>,
    /// Why the last attempt failed.
    pub error: Option<String>,
    pub retry: Option<Box<Retry>>,
    /// The service picked in the last attempt.
    pub service: Option<ProviderKind>,
}

/// What to run again once logged in: a dialog's action with its values.
#[derive(Debug, Clone)]
pub struct Retry {
    /// Said on the button: `push main` → "Log in and push main".
    pub label: String,
    pub purpose: Purpose,
    pub values: Vec<String>,
}

/// How to run an operation the server refused again after logging in;
/// `None` for one that cannot simply run again (deleting branches).
pub(super) fn retry_after_login(kind: &OpKind, label: &str, repo: RepoId) -> Option<Retry> {
    let (purpose, values) = match kind.clone() {
        OpKind::Fetch => (Purpose::Fetch, Vec::new()),
        OpKind::Pull(mode) => (Purpose::Pull { repo, mode }, Vec::new()),
        OpKind::Push {
            branch: Some(branch),
            to: Some(to),
            offer_force: true,
            tags,
        } if label.starts_with("publish ") => (Purpose::Publish { branch, tags }, vec![to.remote]),
        OpKind::Push {
            branch: Some(branch),
            to,
            offer_force: true,
            tags,
        } => (
            Purpose::Push {
                repo,
                branch,
                to,
                tags,
                allow_configured_rewrites: false,
            },
            Vec::new(),
        ),
        OpKind::Remote(RemoteOp::PushTag { remote, name }) => {
            (Purpose::PushTag { remote, name }, Vec::new())
        }
        OpKind::Remote(RemoteOp::UpdateSubmodules) => (Purpose::UpdateSubmodules, Vec::new()),
        OpKind::Remote(RemoteOp::LfsPull) => (Purpose::LfsPull, Vec::new()),
        // Already confirmed to overwrite: the same force push again.
        OpKind::Push {
            branch,
            to,
            offer_force: false,
            ..
        } => (Purpose::ForcePush { branch, to }, Vec::new()),
        _ => return None,
    };
    Some(Retry {
        label: label.to_owned(),
        purpose,
        values,
    })
}

/// The URL on `protocol://host` that `retry` reads or writes, if it names
/// one (a clone's URL, a git command's argument), without its user name.
fn retry_url(retry: &Retry, protocol: &str, host: &str) -> Option<String> {
    let args = match &retry.purpose {
        Purpose::RunGit(invocation) => invocation.args(),
        _ => &[],
    };
    retry
        .values
        .iter()
        .chain(args)
        .filter(|value| value.contains("://"))
        .find(|value| credential::server_of(value).is_some_and(|(p, h)| p == protocol && h == host))
        .map(|url| without_user(url))
}

/// Compact server label for notices in settings.
fn server_label(protocol: &str, host: &str) -> String {
    if protocol == "https" {
        host.to_owned()
    } else {
        format!("{protocol}://{host}")
    }
}

/// The user name field's hint: a service that names the token's user
/// fills it in.
fn user_placeholder(server: Option<&(String, String)>, provider: ProviderKind) -> &'static str {
    let fills = server
        .and_then(|(protocol, host)| PROVIDERS.user_api(provider, protocol, host))
        .is_some_and(|api| api.fills_user);
    if fills {
        "leave empty to fill in from the token"
    } else {
        ""
    }
}

/// Where `provider` sits among the log-in dialog's options.
fn service_index(provider: ProviderKind) -> usize {
    ProviderKind::ALL
        .iter()
        .position(|p| *p == provider)
        .unwrap_or(ProviderKind::ALL.len() - 1)
}

/// The log-in dialog's service row, once a server is typed: the guess
/// from its name (or the one kept for it) is selected, and any can be
/// picked, as a name can mislead (`github.corp.com` running GitLab).
fn service_row(
    server: Option<&(String, String)>,
    provider: ProviderKind,
) -> Option<(String, Vec<Opt>, usize)> {
    server.map(|_| {
        let options = ProviderKind::ALL
            .iter()
            .map(|p| Opt::new(p.name()))
            .collect();
        ("Service".to_owned(), options, service_index(provider))
    })
}

/// The log-in dialog's token line: what to make and, for a known service,
/// a button to the page that makes it.
fn token_link((protocol, host): &(String, String), provider: ProviderKind) -> Link {
    let Some(setup) = PROVIDERS.token_setup(provider, protocol, host) else {
        return Link {
            text: "Enter an access token or server password.".to_owned(),
            open: None,
        };
    };
    Link {
        text: setup.guidance.to_owned(),
        open: setup.page.map(|page| ("Get token ↗".to_owned(), page)),
    }
}

/// The server of a remote URL: only an explicit `http(s)://` one, as a
/// bare word in a remote is a local path.
fn url_server(url: &str) -> Option<(String, String)> {
    url.split_once("://")?;
    credential::server_of(url)
}

/// The server typed in the log-in dialog: an `http(s)://` URL, or a bare
/// host taken as https (`github.com`, `git.example.com:8443`).
pub(super) fn login_server(input: &str) -> Option<(String, String)> {
    credential::server_of(input)
}

/// What the log-in dialog's fields lack, if anything (server, user name,
/// token). Updating an account's token keeps its server and user.
pub(super) fn check_login(
    values: &[String],
    updating: Option<&Account>,
    service: Option<ProviderKind>,
) -> Option<String> {
    let value = |i: usize| values.get(i).map(String::as_str).unwrap_or_default();
    let server = login_server(value(0));
    let fills_user = service
        .zip(server.as_ref())
        .and_then(|(kind, (protocol, host))| PROVIDERS.user_api(kind, protocol, host))
        .is_some_and(|api| api.fills_user);
    if server.is_none() {
        Some(
            "Enter a server like github.com or https://git.example.com. SSH remotes use SSH keys."
                .into(),
        )
    } else if value(1).trim().is_empty() && !fills_user {
        Some("a user name is required".into())
    } else if value(2).trim().is_empty() {
        Some("a token is required".into())
    } else if let Some(account) = updating
        && (server != Some((account.protocol.clone(), account.host.clone()))
            || value(1) != account.username)
    {
        Some(format!(
            "This updates {}'s token on {}. Use + Add account to log in as someone else.",
            account.username,
            server_label(&account.protocol, &account.host)
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_login_(values: &[String], updating: Option<&Account>) -> Option<String> {
        check_login(values, updating, None)
    }

    fn values(v: [&str; 3]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_login_needs_an_https_server_a_user_and_a_token() {
        assert_eq!(
            check_login_(&values(["https://github.com", "me", "tok"]), None),
            None
        );
        assert_eq!(
            check_login_(&values(["http://gitlab.local:8080", "me", "tok"]), None),
            None
        );
        assert_eq!(
            check_login_(
                &values(["https://gitlab.example.com/a/b.git", "me", "tok"]),
                None
            ),
            None
        );
        assert!(check_login_(&values(["", "me", "tok"]), None).is_some());
        // A bare host is taken as https.
        assert_eq!(
            check_login_(&values(["github.com", "me", "tok"]), None),
            None
        );
        assert_eq!(
            login_server("github.com"),
            login_server("https://github.com")
        );
        assert_eq!(
            login_server("git.example.com:8443"),
            Some(("https".to_owned(), "git.example.com:8443".to_owned()))
        );
        assert_eq!(
            url_server("github.com"),
            None,
            "a remote's bare word is a path"
        );
        assert!(
            check_login_(&values(["https://", "me", "tok"]), None)
                .is_some_and(|e| e.contains("github.com"))
        );
        assert!(
            check_login_(&values(["git@github.com:a/b.git", "me", "tok"]), None)
                .is_some_and(|e| e.contains("SSH"))
        );
        assert!(check_login_(&values(["https://github.com", "", "tok"]), None).is_some());
        // A service that names the token's user needs none typed.
        let github = Some(ProviderKind::GitHub);
        assert_eq!(
            check_login(&values(["https://github.com", "", "tok"]), None, github),
            None
        );
        let gitlab = Some(ProviderKind::GitLab);
        assert!(check_login(&values(["https://gitlab.com", "", "tok"]), None, gitlab).is_some());
        assert!(check_login_(&values(["https://github.com", "me", ""]), None).is_some());
    }

    #[test]
    fn updating_a_token_keeps_the_account_s_server_and_user() {
        let account = Account {
            protocol: "https".into(),
            host: "github.com".into(),
            username: "me".into(),
        };
        let check = |v| check_login_(&values(v), Some(&account));
        assert_eq!(check(["https://github.com", "me", "tok"]), None);
        assert_eq!(check(["https://github.com/a/b.git", "me", "tok"]), None);
        assert!(
            check(["https://github.com", "you", "tok"]).is_some_and(|e| e.contains("Add account"))
        );
        assert!(
            check(["https://gitlab.com", "me", "tok"]).is_some_and(|e| e.contains("Add account"))
        );
        assert!(check(["http://github.com", "me", "tok"]).is_some());
    }

    #[test]
    fn refused_syncs_run_again_as_they_were() {
        let repo = RepoId::default();
        let to = super::super::PushTo {
            remote: "origin".into(),
            refspec: "topic:topic".into(),
        };
        let push = |to: Option<super::super::PushTo>, offer_force| OpKind::Push {
            branch: Some("topic".into()),
            to,
            offer_force,
            tags: None,
        };
        let retry = |kind: &OpKind, label: &str| retry_after_login(kind, label, repo);

        let r = retry(&push(Some(to.clone()), true), "publish topic").expect("publish");
        assert!(matches!(r.purpose, Purpose::Publish { .. }));
        assert_eq!(r.values, ["origin"], "to the same remote");
        let r = retry(&push(None, true), "push topic").expect("push");
        assert!(matches!(
            r.purpose,
            Purpose::Push {
                to: None,
                allow_configured_rewrites: false,
                ..
            }
        ));
        let r = retry(&push(Some(to), false), "force push (with lease)").expect("force");
        assert!(matches!(r.purpose, Purpose::ForcePush { to: Some(_), .. }));
        assert!(matches!(
            retry(&OpKind::Fetch, "fetch").map(|r| r.purpose),
            Some(Purpose::Fetch)
        ));
        assert!(matches!(
            retry(&OpKind::Pull(gf_git::PullMode::Rebase), "pull").map(|r| r.purpose),
            Some(Purpose::Pull {
                mode: gf_git::PullMode::Rebase,
                ..
            })
        ));
        let tag = OpKind::Remote(RemoteOp::PushTag {
            remote: "origin".into(),
            name: "v1".into(),
        });
        assert!(matches!(
            retry(&tag, "push tag v1").map(|r| r.purpose),
            Some(Purpose::PushTag { .. })
        ));
        assert!(retry(&OpKind::Commit, "commit").is_none());
        assert!(retry(&OpKind::DeleteBranches("/g".into()), "delete").is_none());
    }

    #[test]
    fn only_servers_with_several_accounts_ask_for_git_s_default() {
        let a = |host: &str, user: &str| Account {
            protocol: "https".into(),
            host: host.into(),
            username: user.into(),
        };
        let accounts = [
            a("github.com", "work"),
            a("gitlab.com", "me"),
            a("github.com", "personal"),
            a("github.com", "bot"),
        ];
        assert_eq!(
            shared_servers(&accounts),
            [("https".to_owned(), "github.com".to_owned())]
        );
        assert!(shared_servers(&accounts[..2]).is_empty());
    }

    #[test]
    fn a_retried_operation_s_own_url_checks_the_login() {
        let retry = |purpose, values: &[&str]| Retry {
            label: "clone".into(),
            purpose,
            values: values.iter().map(|v| (*v).to_owned()).collect(),
        };
        let clone = retry(
            Purpose::Clone,
            &["https://me@git.example.com/team/app.git", "/tmp/app"],
        );
        assert_eq!(
            retry_url(&clone, "https", "git.example.com").as_deref(),
            Some("https://git.example.com/team/app.git")
        );
        assert_eq!(
            retry_url(&clone, "https", "github.com"),
            None,
            "another server"
        );
        assert_eq!(retry_url(&clone, "http", "git.example.com"), None);
        let git = retry(
            Purpose::RunGit(super::super::prompt_commands::GitInvocation::new(
                vec![
                    "clone".into(),
                    "https://github.com/a/b.git".into(),
                    "b".into(),
                ],
                std::path::PathBuf::new(),
                None,
            )),
            &[],
        );
        assert_eq!(
            retry_url(&git, "https", "github.com").as_deref(),
            Some("https://github.com/a/b.git")
        );
        assert_eq!(
            retry_url(&retry(Purpose::Fetch, &[]), "https", "github.com"),
            None
        );
    }

    #[test]
    fn a_refresh_says_how_many_accounts_it_could_check() {
        assert!(refreshed_note(0, 0).contains("no accounts"));
        assert!(refreshed_note(0, 2).contains("no open repository"));
        assert_eq!(refreshed_note(2, 2), "↻ accounts checked");
        assert!(refreshed_note(1, 3).starts_with("↻ 1 of 3 accounts checked"));
    }

    #[test]
    fn login_notes_fit_the_status_bar() {
        let account = Account {
            protocol: "https".into(),
            host: "gitlab.example.com".into(),
            username: "someone".into(),
        };
        for check in [
            LoginCheck::Verified,
            LoginCheck::Accepted,
            LoginCheck::Reachable,
            LoginCheck::NotChecked,
        ] {
            let (_, text) = login_note(&account, &check, None);
            assert!(text.chars().count() <= 60, "{text}");
        }
        let (kind, text) = login_note(&account, &LoginCheck::Accepted, Some("repo"));
        assert_eq!(kind, NoteKind::Error);
        assert!(text.chars().count() <= 60, "{text}");
    }

    #[test]
    fn http_servers_keep_their_scheme_in_the_dialog() {
        assert_eq!(server_label("https", "github.com"), "github.com");
        assert_eq!(server_label("http", "10.0.0.5"), "http://10.0.0.5");
    }
}
