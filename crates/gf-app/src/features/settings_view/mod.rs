//! App-wide preferences: a grouped section list on the left (↑/↓, ⌘1–⌘9)
//! and the chosen section on the right, made of [`parts`].
//!
//! ACCOUNTS shows saved HTTPS logins and the servers used by open
//! repositories. SSH remotes use the user's SSH setup. The other sections make the
//! `:` prompt settings (`:theme`, `:editor`,
//! `:confirm reset`) clickable.

mod appearance;
mod parts;
pub mod roles;
pub mod search;

use crate::theme::space as scale;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gf_config::{DEFAULT_CLONE_ROOT, JiraSettings, Settings};
use gf_hosting::Account;
use iced::widget::{Column, button, column, container, row, space};
use iced::{Alignment, Element, Length, Padding};

use crate::keymap::{Action, Keymap};
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, mono};
use parts::{card, desc as dim, heading, note, say, setting, switch};

/// Smallest and largest font size offered.
pub const FONT_SIZES: std::ops::RangeInclusive<u16> = 10..=20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    General,
    Appearance,
    Keyboard,
    Editor,
    Git,
    Accounts,
    Connections,
    Roles,
    Jira,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::General,
        Self::Appearance,
        Self::Keyboard,
        Self::Editor,
        Self::Git,
        Self::Accounts,
        Self::Connections,
        Self::Roles,
        Self::Jira,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "GENERAL",
            Self::Appearance => "APPEARANCE",
            Self::Keyboard => "KEYBOARD",
            Self::Git => "GIT & WORKTREES",
            Self::Editor => "EDITOR & TERMINAL",
            Self::Connections => "CONNECTIONS",
            Self::Roles => "ROLES",
            Self::Accounts => "ACCOUNTS",
            Self::Jira => "JIRA",
        }
    }

    /// The group this one starts in the list, if it is the first of one.
    fn group(self) -> Option<&'static str> {
        match self {
            Self::General => Some("APP"),
            Self::Git => Some("GIT"),
            Self::Connections => Some("AGENTS"),
            Self::Jira => Some("INTEGRATIONS"),
            _ => None,
        }
    }

    /// The `n`th section (0-based), for ⌘1–⌘9.
    pub fn nth(n: usize) -> Option<Self> {
        Self::ALL.get(n).copied()
    }
}

/// Something read in the background for the page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Probe<T> {
    #[default]
    Checking,
    Known(T),
    Failed(String),
}

/// A server the open repositories' remotes point at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUse {
    /// `https`, `http` or `ssh`.
    pub protocol: String,
    pub host: String,
    /// The first remote URL on it, without a user name (checks a login).
    pub url: String,
    pub repositories: RepositoryList,
}

/// Open repositories for a host, counted once across remotes and worktrees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryList {
    seen: BTreeSet<PathBuf>,
    first: String,
    tooltip: String,
}

impl RepositoryList {
    pub fn add(&mut self, common_dir: &Path, name: &str) {
        if self.seen.insert(common_dir.to_path_buf()) {
            if self.first.is_empty() {
                self.first = name.to_owned();
            } else {
                self.tooltip.push('\n');
            }
            self.tooltip.push_str(name);
        }
    }

    fn view<'a>(&self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        match self.seen.len() {
            0 => None,
            1 => Some(dim(t, self.first.clone()).into()),
            count => Some(widgets::tip(
                t,
                dim(t, format!("{} and {} more", self.first, count - 1)),
                self.tooltip.clone(),
            )),
        }
    }
}

/// What an account's local credential and optional remote check established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStatus {
    Missing,
    Saved,
    /// A repository on the server was read with the token.
    Verified,
    /// The service's API accepted the token.
    Accepted,
    Rejected,
}

impl ServerUse {
    /// Display label for the remote list.
    pub fn label(&self) -> String {
        if self.protocol == "https" {
            self.host.clone()
        } else {
            format!("{}://{}", self.protocol, self.host)
        }
    }
}

/// A login server: (protocol, host).
pub type Server = (String, String);

/// The page's own state; the values themselves are in [`Settings`].
#[derive(Debug, Default)]
pub struct Page {
    pub section: Section,
    pub probe_generation: u64,
    /// A credential write is in flight, so another one must wait.
    pub changing_login: bool,
    /// HTTP(S) servers of the open tabs' remotes.
    pub servers: Vec<ServerUse>,
    /// SSH servers of the open tabs' remotes.
    pub ssh: Vec<ServerUse>,
    /// git's credential helper for each server in use (`None`: there is
    /// none), as Git's URL-specific config can set one per server.
    pub helpers: Vec<(Server, Probe<Option<String>>)>,
    pub tokens: Vec<(Account, Probe<AccountStatus>)>,
    /// For a server with more than one account, or none in gf: the user
    /// git hands out where a remote URL names nobody (see
    /// [`Page::default_user`]).
    pub defaults: Vec<(Server, Probe<Option<String>>)>,
    /// What the sections are searched for.
    pub search: String,
    /// KEYBOARD: what the list of shortcuts is narrowed to.
    pub key_filter: String,
    /// KEYBOARD: the shortcut waiting for its new key to be pressed.
    pub capturing: Option<Action>,
    /// Why the key pressed for it was not taken.
    pub capture_error: Option<String>,
    /// EDITOR: the editor list is dropped down.
    pub editor_open: bool,
    /// Why the editor did not open (shown under its row until a pick).
    pub editor_error: Option<String>,
    /// CONNECTIONS: each agent and whether gf's hook is in its settings.
    pub agents: Vec<AgentRow>,
    /// CONNECTIONS: why the last change of an agent's settings failed, by
    /// its key, until a later change of it works.
    pub failures: Vec<(&'static str, String)>,
    /// ROLES: what an agent can be started as.
    pub roles: roles::State,
}

/// CONNECTIONS: one agent CLI.
#[derive(Debug, Clone)]
pub struct AgentRow {
    pub provider: &'static gf_agent::Provider,
    /// Its settings file, where the hook goes.
    pub file: PathBuf,
    /// The CLI is on the `PATH` gf gives its shells.
    pub found: bool,
    pub hook: Probe<gf_agent::install::HookState>,
    /// What to do once after installing (Codex: trust it in /hooks).
    pub after_install: Option<&'static str>,
    /// Who has its status line, through which gf reads the plan's limits.
    pub line: gf_agent::status_line::LineState,
    /// Another file the agent loads a gf hook from too.
    pub additional_hook_file: Option<PathBuf>,
    /// Whether it can exchange messages with other agents through gf.
    pub messages: Probe<gf_agent::register::ServerState>,
}

impl AgentRow {
    /// gf's hook is in its settings.
    pub fn connected(&self) -> bool {
        matches!(&self.hook, Probe::Known(state) if state.installed())
    }

    /// It can write to other agents. gf follows them by their hooks: without
    /// one it does not know who is where.
    pub fn exchanges_messages(&self) -> bool {
        self.connected() && matches!(&self.messages, Probe::Known(state) if state.registered())
    }

    /// That hook lacks events this gf reads.
    pub fn outdated(&self) -> bool {
        use gf_agent::install::HookState;
        matches!(
            self.hook,
            Probe::Known(HookState::Outdated(_) | HookState::Broken(_))
        )
    }

    /// It reports to gf but cannot write to other agents yet: an older gf
    /// set it up, or it was not installed then.
    pub fn without_messages(&self) -> bool {
        use gf_agent::register::ServerState;
        self.found
            && self.connected()
            && gf_agent::provider::find(self.provider.key).is_some()
            && matches!(self.messages, Probe::Known(ServerState::Absent))
    }

    /// Enabling it again would add something.
    pub fn incomplete(&self) -> bool {
        // One gf no longer follows is only ever taken out.
        gf_agent::provider::find(self.provider.key).is_some()
            && (self.outdated() || self.without_messages() || self.without_limits())
    }

    /// It reports to gf, but not the limits of its plan while it is used.
    pub fn without_limits(&self) -> bool {
        self.found && self.connected() && self.line.open()
    }
}

impl Page {
    pub fn shows_roles(&self) -> bool {
        self.section == Section::Roles
    }

    /// The agents gf can start for the user: installed, with gf's hook,
    /// and not one gf no longer follows.
    pub fn connected_agents(&self) -> impl Iterator<Item = &'static gf_agent::Provider> + '_ {
        self.agents
            .iter()
            .filter(|row| row.found && row.connected())
            .filter_map(|row| gf_agent::provider::find(row.provider.key))
    }

    /// Whether the agent with this key can write to the others through gf.
    pub fn exchanges_messages(&self, key: &str) -> bool {
        self.agents
            .iter()
            .any(|row| row.provider.key == key && row.exchanges_messages())
    }

    /// The connected agents an older gf set up, without all this one uses.
    pub fn incomplete_agents(&self) -> impl Iterator<Item = &'static gf_agent::Provider> + '_ {
        self.agents
            .iter()
            .filter(|row| row.found && row.incomplete())
            // A status line that another app has, or took from gf, is for
            // the user to give: the status line does not go on about it.
            .filter(|row| {
                row.outdated()
                    || row.without_messages()
                    || row.line == gf_agent::status_line::LineState::Free
            })
            .filter_map(|row| gf_agent::provider::find(row.provider.key))
    }

    /// The agents installed on this machine that do not report to gf yet:
    /// what the status line offers to connect.
    pub fn unconnected_agents(&self) -> impl Iterator<Item = &'static gf_agent::Provider> + '_ {
        use gf_agent::install::HookState;
        self.agents
            .iter()
            .filter(|row| {
                row.found
                    && matches!(
                        row.hook,
                        Probe::Known(HookState::NoFile | HookState::Absent)
                    )
            })
            .filter_map(|row| gf_agent::provider::find(row.provider.key))
    }

    pub fn token(&self, account: &Account) -> &Probe<AccountStatus> {
        static CHECKING: Probe<AccountStatus> = Probe::Checking;
        self.tokens
            .iter()
            .find(|(a, _)| a == account)
            .map_or(&CHECKING, |(_, probe)| probe)
    }

    /// The user git uses on a server shared by several accounts; `None`
    /// for a server with one account (nothing to choose).
    pub fn default_user(&self, protocol: &str, host: &str) -> Option<&Probe<Option<String>>> {
        self.defaults
            .iter()
            .find(|((p, h), _)| p == protocol && h == host)
            .map(|(_, probe)| probe)
    }

    pub fn server(&self, protocol: &str, host: &str) -> Option<&ServerUse> {
        self.servers
            .iter()
            .find(|s| s.protocol == protocol && s.host == host)
    }
}

/// What the page shows besides its own state.
pub struct Props<'a> {
    pub page: &'a Page,
    pub settings: &'a Settings,
    /// Current system appearance, including when a fixed theme is active.
    pub system_dark: bool,
    /// The git program gf runs (named when it is missing).
    pub git: String,
    pub git_missing: bool,
    /// The credential helper this platform offers when git has none:
    /// (`credential.helper` value, its name).
    pub offer_helper: Option<(&'static str, &'static str)>,
    pub keymap: &'a Keymap,
    pub editor: EditorRow,
    /// The active repository and its saved Jira link settings.
    pub jira: Option<(String, Option<&'a JiraSettings>)>,
    /// What `Check for updates` found, shown beside it.
    pub update: UpdateStatus,
}

/// Beside `Check for updates`: what the last look for a new gf found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    /// Not looked yet since gf started.
    #[default]
    Unknown,
    Checking,
    /// Nothing newer; how long ago GitHub said so (`5m`).
    Newest {
        ago: String,
    },
    /// This version is out (the status line's button updates).
    Out(String),
    /// Asked for, and GitHub could not be reached.
    Failed(String),
}

fn update_status<'a>(t: &'a Tokens, status: &UpdateStatus) -> Element<'a, Message> {
    match status {
        UpdateStatus::Unknown => dim(t, say(t, "not checked yet")).into(),
        UpdateStatus::Checking => dim(t, say(t, "checking…")).into(),
        UpdateStatus::Newest { ago } => widgets::tip(
            t,
            row![
                colored(t, "✓ up to date", t.success()),
                dim(
                    t,
                    if ago == "now" {
                        "checked just now".to_owned()
                    } else {
                        format!("checked {ago} ago")
                    }
                ),
            ]
            .spacing(scale::S),
            format!("gf {} is the newest version", env!("CARGO_PKG_VERSION")),
        ),
        UpdateStatus::Out(version) => widgets::tip(
            t,
            colored(t, format!("↑ gf {version} is out"), t.accent()),
            "press ↑ in the bottom bar to update".into(),
        ),
        UpdateStatus::Failed(e) => {
            widgets::tip(t, colored(t, "✗ could not check", t.error()), e.clone())
        }
    }
}

/// GENERAL: updates, confirmations, notifications and where clones go.
fn general<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let check = p.settings.updates.check;
    let check_now = widgets::tip(
        t,
        widgets::text_button(
            t,
            "Check for updates",
            None,
            (p.update != UpdateStatus::Checking).then_some(Message::CheckForUpdates),
        ),
        "see now whether a newer version is available".into(),
    );
    let updates = vec![
        setting(
            t,
            "version",
            Some(
                column![
                    mono(t, concat!("gf ", env!("CARGO_PKG_VERSION"))),
                    update_status(t, &p.update)
                ]
                .spacing(scale::XXS)
                .into(),
            ),
            Some(check_now),
        ),
        setting(
            t,
            "check for updates automatically",
            note(
                t,
                if check {
                    "when gf starts, then once a week"
                } else {
                    "only when you press Check for updates"
                },
            ),
            Some(switch(t, check, Message::ToggleUpdateCheck)),
        ),
    ];

    let clone_root = p
        .settings
        .repos
        .clone_root
        .as_deref()
        .map_or_else(|| DEFAULT_CLONE_ROOT.to_owned(), widgets::format::tilde);
    let clone = setting(
        t,
        "folder for cloned repositories",
        note(
            t,
            format!("repositories you clone are saved in {clone_root}"),
        ),
        Some(change(t, Message::EditCloneRoot)),
    );

    let mut page = Column::new()
        .spacing(scale::M)
        .push(heading(t, "GENERAL", None, None))
        .push(card(t, Some("UPDATES"), updates))
        .push(card(t, Some("CLONE"), vec![clone]));
    if crate::platform::notify::AVAILABLE {
        let on = p.settings.terminal.notifications;
        let notify = setting(
            t,
            "notify me about AI agents",
            note(
                t,
                if on {
                    "when an agent needs your answer or finishes a long task while gf is in the background"
                } else {
                    "no notification; the Dock icon still bounces"
                },
            ),
            Some(switch(t, on, Message::ToggleNotifications)),
        );
        page = page.push(card(t, Some("NOTIFICATIONS"), vec![notify]));
    }
    page.push(confirmations(t, p.settings)).into()
}

fn change<'a>(t: &'a Tokens, m: Message) -> Element<'a, Message> {
    widgets::text_button(t, "Change", None, Some(m))
}

/// EDITOR: what is chosen and what the dropdown offers.
#[derive(Debug, Clone)]
pub struct EditorRow {
    /// The editor's name, or the command.
    pub shown: String,
    /// Under the row: how it was chosen, what opens with it.
    pub note: String,
    pub options: Vec<EditorOption>,
}

/// A line of the editor dropdown.
#[derive(Debug, Clone)]
pub struct EditorOption {
    pub label: String,
    /// Dim at the right: the path, or what the line does.
    pub hint: String,
    pub pick: EditorPick,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorPick {
    /// The first editor found.
    Auto,
    /// An installed editor by name.
    Named(String),
    /// Asks where the chosen editor is.
    Location,
    /// Asks for a command line.
    Custom,
}

#[derive(Debug, Clone)]
pub enum Message {
    Section(Section),
    /// KEYBOARD's search field.
    KeyFilter(String),
    /// The field above the sections.
    Search(String),
    /// A setting the search found was picked.
    Found(Section, &'static str),
    EditJira,
    DisableJira,
    SetTheme(&'static str),
    SetCorners(gf_config::Corners),
    SetDensity(gf_config::Density),
    /// Font size one step smaller (`-1`) or larger (`1`).
    FontSize(i8),
    /// Open the log-in dialog with the current repository's host if available.
    AddAccount,
    RefreshAccounts,
    /// Open the log-in dialog for this server (as typed there).
    LogInTo(String),
    /// Save a new token for the same user.
    UpdateToken(Account),
    /// Remove the account's saved credential (asks first).
    LogOut(Account),
    /// Ask which hosting service this host is (its tag was clicked).
    PickService(String),
    /// List a login git already has (made outside gf) as an account.
    AdoptLogin(Account),
    /// Make git keep logins with this credential helper (asks first).
    UseHelper(&'static str),
    /// Ask for the git executable (`git.executable`).
    EditGit,
    /// Drop the editor list down, or fold it up.
    ToggleEditors,
    CloseEditors,
    PickEditor(EditorPick),
    EditCloneRoot,
    /// Ask for the lines of scrollback each shell keeps.
    EditScrollback,
    /// ⌥ as Meta in the shells, or the layout's characters.
    ToggleOptionAsMeta,
    /// Turn the system notifications about agents on or off.
    ToggleNotifications,
    /// Turn copying `.worktreeinclude` files into new worktrees on or off.
    ToggleCopyIncluded,
    /// Turn looking for new versions by itself on or off.
    ToggleUpdateCheck,
    /// Look for a new version now.
    CheckForUpdates,
    /// Put gf's hook and MCP server into this agent's settings (`true`), or
    /// take them out (asks first).
    AgentHook(&'static str, bool),
    Role(roles::Message),
    /// Wait for the next ⌘ key press as this shortcut's key.
    ChangeKey(Action),
    /// Stop waiting for a key press.
    CancelKey,
    /// Back to the shortcut's default key.
    ResetKey(Action),
    ResetAllKeys,
    /// Ask again before `settings.confirm.skip[i]`.
    AskAgain(usize),
    AskAgainAll,
    Close,
}

pub fn view<'a>(t: &'a Tokens, p: Props<'a>) -> Element<'a, Message> {
    let header = row![
        settings_title(t),
        space().width(Length::Fill),
        widgets::icon_button(t, "×", t.dim, "close  esc", Message::Close),
    ]
    .spacing(scale::M)
    .align_y(Alignment::Center);

    let section = p.page.section;
    let nav = column![
        search::field(t, &p.page.search),
        container(widgets::scroll(search::nav(t, p.page))).height(Length::Fill),
        dim(t, "⌘F search · ↑/↓ section")
    ]
    .spacing(scale::M);

    let content: Element<'a, Message> = match section {
        Section::General => general(t, &p),
        Section::Appearance => appearance::view(t, &p.settings.appearance, p.system_dark),
        Section::Keyboard => keys(t, p.page, p.keymap),
        Section::Git => git(t, &p),
        Section::Editor => editor(t, &p),
        Section::Connections => agents(t, p.page),
        Section::Roles => column![
            heading(
                t,
                "ROLES",
                None,
                Some(p.page.roles.new_button(t).map(Message::Role))
            ),
            p.page.roles.view(t).map(Message::Role)
        ]
        .spacing(scale::M)
        .into(),
        Section::Accounts => accounts(t, &p),
        Section::Jira => jira(t, p.jira),
    };
    // The roles fill the window: their list and text scroll by themselves.
    let content = if p.page.shows_roles() {
        content
    } else {
        widgets::scroll(
            container(content)
                .max_width(t.cols(CONTENT_COLS))
                .padding(Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 4.0,
                    left: 0.0,
                }),
        )
    };
    let body = row![
        container(nav).width(t.cols(24)).height(Length::Fill),
        vline(t),
        content,
    ]
    .spacing(scale::L)
    .height(Length::Fill);

    // gf can't do anything without git: say so above every section.
    let missing = p.git_missing.then(|| {
        colored(
            t,
            format!(
                "⚠ git was not found (`{}`). Install Git, or set where it is under Git & worktrees (⌘5), then restart gf.",
                p.git
            ),
            t.warning(),
        )
    });
    let window = container(
        Column::new()
            .push(header)
            .extend(missing.map(Element::from))
            .push(hline(t))
            .push(body)
            .spacing(scale::M),
    )
    .padding(Padding::from([t.gap(12.0), t.gap(16.0)]))
    .width(Length::Fill)
    .max_width(t.cols(WINDOW_COLS))
    .height(Length::Fill)
    .max_height(t.font_size * WINDOW_LINES)
    .style(style::floating_panel(t, t.accent()));
    // As large as the app's window allows, with a margin around it.
    container(window)
        .padding(t.gap(24.0))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

/// The page's largest width, and the text's within it.
const WINDOW_COLS: usize = 130;
const CONTENT_COLS: usize = 96;
/// The page's largest height, in font sizes.
const WINDOW_LINES: f32 = 52.0;

/// The window's own title: it has no `┌─` before it, unlike the others.
fn settings_title<'a>(t: &Tokens) -> iced::widget::Text<'a> {
    if t.look.neutral_controls {
        widgets::window_title(t, "Settings", t.accent())
    } else {
        colored(t, "Settings", t.accent())
    }
}

fn hline<'a>(t: &'a Tokens) -> Element<'a, Message> {
    let color = t.border;
    container(space().width(Length::Fill).height(1))
        .style(move |_| container::Style::default().background(color))
        .into()
}

fn vline<'a>(t: &'a Tokens) -> Element<'a, Message> {
    let color = t.border;
    container(space().width(1).height(Length::Fill))
        .style(move |_| container::Style::default().background(color))
        .into()
}

fn accounts<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let page = p.page;
    let accounts = &p.settings.accounts;
    let mut col = Column::new().spacing(scale::M).push(heading(
        t,
        "ACCOUNTS",
        None,
        Some(
            row![
                widgets::tip(
                    t,
                    widgets::text_button(
                        t,
                        "Refresh",
                        None,
                        (!page.changing_login).then_some(Message::RefreshAccounts)
                    ),
                    "check that your saved logins still work".into(),
                ),
                widgets::text_button(
                    t,
                    "+ Add account",
                    None,
                    (!page.changing_login).then_some(Message::AddAccount)
                ),
            ]
            .spacing(scale::S)
            .wrap()
            .into(),
        ),
    ));
    if page.changing_login {
        col = col.push(dim(t, "… saving your login"));
    }
    col = col.extend(helper_notice(t, p));
    if accounts.is_empty() {
        col = col.push(dim(
            t,
            "No accounts yet. Add one to use private repositories over HTTPS.",
        ));
    }
    let services = &p.settings.services;
    for account in accounts {
        col = col.push(account_card(t, page, services, account));
    }

    let others: Vec<&ServerUse> = page
        .servers
        .iter()
        .filter(|s| {
            !accounts
                .iter()
                .any(|a| a.protocol == s.protocol && a.host == s.host)
        })
        .collect();
    if !others.is_empty() {
        col = col.push(subheading(t, "SERVERS WITHOUT AN ACCOUNT"));
        for server in others {
            col = col.push(server_card(t, page, services, server));
        }
    }
    if !page.ssh.is_empty() {
        col = col.push(subheading(t, "SSH SERVERS · USE YOUR SSH KEYS"));
        for server in &page.ssh {
            col = col.push(
                column![mono(t, server.host.as_str())]
                    .extend(server.repositories.view(t).map(|list| {
                        container(list)
                            .padding(Padding {
                                left: t.cols(2),
                                ..Padding::ZERO
                            })
                            .into()
                    }))
                    .spacing(scale::XXS),
            );
        }
    }
    col.push(dim(
        t,
        "Git's password manager keeps your tokens; gf does not store them.",
    ))
    .into()
}

/// The title of a list below another one, set apart from it.
fn subheading<'a>(t: &'a Tokens, title: &'a str) -> Element<'a, Message> {
    container(widgets::panel_title(t, title, None))
        .padding(Padding {
            top: 2.0 * t.look.extra_gap,
            ..Padding::ZERO
        })
        .into()
}

/// The host's service; a click asks which one it is (the name can
/// mislead, or tell nothing).
fn provider_tag<'a>(
    t: &'a Tokens,
    services: &BTreeMap<String, String>,
    host: &str,
) -> Element<'a, Message> {
    let provider = crate::hosting::PROVIDERS.for_host(services, host);
    let tag = button(colored(t, provider.name(), t.accent()))
        .padding(0)
        .style(style::glyph_button(t, t.accent()))
        .on_press(Message::PickService(host.to_owned()));
    container(widgets::tip(t, tag, "change the service type".into()))
        .width(t.cols(10))
        .into()
}

fn account_card<'a>(
    t: &'a Tokens,
    page: &Page,
    services: &BTreeMap<String, String>,
    account: &'a Account,
) -> Element<'a, Message> {
    let token = page.token(account);
    let needs_token = matches!(
        token,
        Probe::Known(AccountStatus::Missing | AccountStatus::Rejected)
    );
    // The token page is offered in the log-in dialog, where the token
    // is typed: a saved login has no use for it.
    let top = row![
        provider_tag(t, services, &account.host),
        mono(t, server_label(account)),
        dim(t, "as"),
        mono(t, account.username.as_str()),
    ]
    .spacing(scale::S)
    .align_y(Alignment::Center);
    let actions = row![
        widgets::text_button(
            t,
            if needs_token {
                "Save token"
            } else {
                "Update token"
            },
            None,
            (!page.changing_login).then(|| Message::UpdateToken(account.clone())),
        ),
        widgets::danger_button(
            t,
            "Remove saved login",
            (!page.changing_login).then(|| Message::LogOut(account.clone())),
        )
    ]
    .spacing(scale::S)
    .wrap();

    let server = page.server(&account.protocol, &account.host);
    let checked_repository = server.map_or("the repository", |server| {
        server.repositories.first.as_str()
    });
    let status: Element<'a, Message> = match token {
        Probe::Checking => dim(t, "… Checking login").into(),
        Probe::Known(AccountStatus::Saved) => widgets::tip(
            t,
            dim(t, "Token saved"),
            "not checked with the server yet".into(),
        ),
        Probe::Known(AccountStatus::Verified) => widgets::tip(
            t,
            colored(t, "✓ Connected", t.success()),
            format!("gf read {checked_repository} with this login"),
        ),
        Probe::Known(AccountStatus::Accepted) => widgets::tip(
            t,
            colored(t, "✓ Token accepted", t.success()),
            "the server accepted the token".into(),
        ),
        Probe::Known(AccountStatus::Missing) => colored(t, "⚠ No saved token", t.warning()).into(),
        Probe::Known(AccountStatus::Rejected) => widgets::tip(
            t,
            colored(t, "⚠ Login rejected", t.warning()),
            format!("the server refused this login for {checked_repository}"),
        ),
        Probe::Failed(e) => dim(t, format!("? Could not check login: {e}")).into(),
    };
    let detail = column![status]
        .extend(shared_server_note(t, page, account))
        .extend(server.and_then(|server| server.repositories.view(t)))
        .push(actions)
        .spacing(scale::XXS);
    column![
        top,
        container(detail).padding(Padding {
            left: t.cols(11),
            ..Padding::ZERO
        })
    ]
    .spacing(scale::XXS)
    .into()
}

/// For a server with several accounts: whether git uses this one where
/// a remote URL names no user, and how to pick it where it does not.
fn shared_server_note<'a>(
    t: &'a Tokens,
    page: &Page,
    account: &'a Account,
) -> Option<Element<'a, Message>> {
    let Probe::Known(default) = page.default_user(&account.protocol, &account.host)? else {
        return None;
    };
    let host = &account.host;
    let user = &account.username;
    if default.as_deref() == Some(user.as_str()) {
        return Some(widgets::tip(
            t,
            dim(t, format!("Used by default on {host}")),
            format!("Remotes on {host} with no user name in the URL use {user}."),
        ));
    }
    let used = default.as_deref().map_or_else(
        || "no saved login".to_owned(),
        |other| format!("{other}'s login"),
    );
    Some(widgets::tip(
        t,
        colored(t, format!("⚠ Not used by default on {host}"), t.warning()),
        format!(
            "Remotes with no user name in the URL get {used}. To use {user}, put it in the \
             remote URL (https://{user}@{host}/…) or run\n\
             git config credential.{protocol}://{host}.username {user}",
            protocol = account.protocol,
        ),
    ))
}

fn server_card<'a>(
    t: &'a Tokens,
    page: &Page,
    services: &BTreeMap<String, String>,
    server: &ServerUse,
) -> Element<'a, Message> {
    let changing_login = page.changing_login;
    let top = row![
        provider_tag(t, services, &server.host),
        mono(t, server.label()),
        space().width(Length::Fill),
    ]
    .spacing(scale::S)
    .align_y(Alignment::Center)
    .push(widgets::text_button(
        t,
        "Add login",
        None,
        (!changing_login)
            .then(|| Message::LogInTo(format!("{}://{}", server.protocol, server.host))),
    ));
    // A login git keeps from elsewhere (the terminal, another app).
    let known = match page.default_user(&server.protocol, &server.host) {
        Some(Probe::Known(Some(user))) => {
            let account = Account {
                protocol: server.protocol.clone(),
                host: server.host.clone(),
                username: user.clone(),
            };
            Some(
                row![
                    dim(t, format!("Git is already signed in as {user}")),
                    widgets::text_button(
                        t,
                        "Add to gf",
                        None,
                        (!changing_login).then_some(Message::AdoptLogin(account)),
                    ),
                ]
                .spacing(scale::S)
                .align_y(Alignment::Center),
            )
        }
        _ => None,
    };
    column![top]
        .extend(known.map(|line| {
            container(line)
                .padding(Padding {
                    left: t.cols(11),
                    ..Padding::ZERO
                })
                .into()
        }))
        .extend(server.repositories.view(t).map(|list| {
            container(list)
                .padding(Padding {
                    left: t.cols(11),
                    ..Padding::ZERO
                })
                .into()
        }))
        .spacing(scale::XXS)
        .into()
}

/// Show a credential helper problem and its setup action when available.
fn helper_notice<'a>(t: &'a Tokens, p: &Props<'a>) -> Option<Element<'a, Message>> {
    let missing: Vec<String> = p
        .page
        .helpers
        .iter()
        .filter(|(_, probe)| *probe == Probe::Known(None))
        .map(|((protocol, host), _)| {
            if protocol == "https" {
                host.clone()
            } else {
                format!("{protocol}://{host}")
            }
        })
        .collect();
    if missing.is_empty() {
        let failed = p.page.helpers.iter().find_map(|(_, probe)| match probe {
            Probe::Failed(e) => Some(e),
            _ => None,
        })?;
        return Some(
            dim(
                t,
                format!("? Could not check how Git saves logins: {failed}"),
            )
            .into(),
        );
    }
    let warning = colored(
        t,
        format!("⚠ Git cannot save logins for {} yet.", missing.join(", ")),
        t.warning(),
    );
    let fix: Element<'a, Message> = match p.offer_helper {
        Some((helper, name)) => widgets::text_button(
            t,
            &format!("Use {name}"),
            None,
            (!p.page.changing_login).then_some(Message::UseHelper(helper)),
        ),
        None => dim(t, "git config --global credential.helper <helper>").into(),
    };
    Some(column![warning, fix].spacing(scale::XS).into())
}

fn server_label(account: &Account) -> String {
    if account.protocol == "https" {
        account.host.clone()
    } else {
        format!("{}://{}", account.protocol, account.host)
    }
}

/// `External editor … [ Visual Studio Code ▾ ]` with its list dropping down
/// over the rows below, as GitHub Desktop's external editor setting.
fn editor_row<'a>(t: &'a Tokens, page: &'a Page, row_: &EditorRow) -> Element<'a, Message> {
    let open = page.editor_open;
    let arrow = if open { "▴" } else { "▾" };
    let toggle = widgets::text_button(
        t,
        &format!("{} {arrow}", row_.shown),
        None,
        Some(Message::ToggleEditors),
    );
    let base = row![space().width(Length::Fill), toggle];
    let list = open.then(|| editor_list(t, row_.options.clone()));
    let control = widgets::dropdown::dropdown(base, list, 0.0, Message::CloseEditors);
    let control = container(control).width(t.cols(EDITOR_COLS));
    let mut about = Column::new().spacing(scale::XXS);
    // Above the row: the list drops down over what is below it.
    if let Some(error) = &page.editor_error {
        about = about.push(colored(t, format!("⚠ {error}"), t.error()));
    }
    let about = about.push(dim(t, row_.note.clone()));
    setting(t, "code editor", Some(about.into()), Some(control.into()))
}

/// Columns of the editor's button and its list.
const EDITOR_COLS: usize = 56;

/// Columns the editors' paths are cut at in their list.
const HINT_COLS: usize = 32;

fn editor_list<'a>(t: &'a Tokens, options: Vec<EditorOption>) -> Element<'a, Message> {
    let height = t.row(1.9);
    let rows = options.into_iter().map(|o| {
        let line = row![
            widgets::current_mark(t, o.current),
            colored(t, o.label, if o.current { t.accent() } else { t.fg })
                .wrapping(iced::widget::text::Wrapping::None),
            // A long path is cut where the row ends.
            container(
                dim(t, widgets::format::truncate_front(&o.hint, HINT_COLS))
                    .wrapping(iced::widget::text::Wrapping::None)
            )
            .width(Length::Fill)
            .align_x(Alignment::End)
            .clip(true),
        ]
        .spacing(scale::S)
        .align_y(Alignment::Center);
        button(container(line).center_y(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .padding(t.pad_x(6.0))
            .style(style::row_button(t, false))
            .on_press(Message::PickEditor(o.pick))
            .into()
    });
    container(Column::with_children(rows))
        .width(Length::Fill)
        .padding(t.gap(1.0))
        .style(crate::theme::style::modal(t, t.accent()))
        .into()
}

/// JIRA: links to tickets, set per repository (unlike every other page).
fn jira<'a>(
    t: &'a Tokens,
    repository: Option<(String, Option<&'a JiraSettings>)>,
) -> Element<'a, Message> {
    let page = Column::new()
        .spacing(scale::M)
        .push(heading(t, "JIRA", None, None));
    let Some((name, jira)) = repository else {
        return page
            .push(dim(t, "Open a repository to set up Jira links for it."))
            .into();
    };
    let row = match jira {
        Some(jira) => {
            let projects = jira.projects().collect::<Vec<_>>().join(", ");
            let about = column![dim(t, format!("{} · {projects}", jira.site()))]
                .push(
                    jira.problem()
                        .map(|problem| colored(t, problem, t.warning())),
                )
                .spacing(scale::XXS);
            let buttons = row![
                widgets::text_button(t, "Edit Jira links", None, Some(Message::EditJira)),
                widgets::danger_button(t, "Disable Jira links", Some(Message::DisableJira)),
            ]
            .spacing(scale::M);
            setting(t, "ticket links", Some(about.into()), Some(buttons.into()))
        }
        None => setting(
            t,
            "ticket links",
            note(
                t,
                "Off: issue keys like PROJ-123 in branches and commits are not links.",
            ),
            Some(widgets::text_button(
                t,
                "Set up Jira links",
                None,
                Some(Message::EditJira),
            )),
        ),
    };
    page.push(dim(
        t,
        format!("These settings are for the repository {name} only."),
    ))
    .push(card(t, None, vec![row]))
    .into()
}

/// GIT: the program gf runs and what new worktrees get.
fn git<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let saved_git = p
        .settings
        .git
        .executable
        .as_ref()
        .map_or_else(|| "git".to_owned(), |g| g.display().to_string());
    let state: Element<'a, Message> = if saved_git != p.git {
        colored(
            t,
            format!("⟳ restart gf to start using {}", git_label(&saved_git)),
            t.warning(),
        )
        .into()
    } else if p.git_missing {
        colored(
            t,
            "✗ not found — install Git, or enter where it is",
            t.error(),
        )
        .into()
    } else if p.settings.git.executable.is_none() {
        dim(t, say(t, "found on your computer")).into()
    } else {
        dim(t, "gf uses this Git for everything it does").into()
    };
    let about = column![mono(t, git_label(&p.git)), state].spacing(scale::XXS);
    let program = setting(
        t,
        "Git gf uses",
        Some(about.into()),
        Some(change(t, Message::EditGit)),
    );
    let copy = p.settings.worktrees.copy_included;
    let local_files = setting(
        t,
        "copy local files to new worktrees",
        note(
            t,
            "files Git ignores (like .env), as listed in the repository's .worktreeinclude file",
        ),
        Some(switch(t, copy, Message::ToggleCopyIncluded)),
    );
    column![
        heading(t, "GIT & WORKTREES", None, None),
        card(t, None, vec![program]),
        card(t, Some("NEW WORKTREES"), vec![local_files]),
    ]
    .spacing(scale::M)
    .into()
}

/// EDITOR: the external editor and gf's own terminal.
fn editor<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let open_in = vec![
        editor_row(t, p.page, &p.editor),
        setting(
            t,
            "terminal",
            note(t, "gf's built-in terminal, inside each worktree's tab"),
            None,
        ),
    ];
    let scrollback = setting(
        t,
        "terminal history",
        note(
            t,
            format!(
                "each terminal keeps the last {} lines to scroll back through",
                p.settings.terminal.scrollback_lines()
            ),
        ),
        Some(change(t, Message::EditScrollback)),
    );
    let meta = p.settings.terminal.option_as_meta;
    let option = setting(
        t,
        "use ⌥ as the Meta key",
        note(
            t,
            if meta {
                "for terminal shortcuts: ⌥B moves back one word"
            } else {
                "off: ⌥ types special characters (⌥B → ∫)"
            },
        ),
        Some(switch(t, meta, Message::ToggleOptionAsMeta)),
    );
    column![
        heading(t, "EDITOR & TERMINAL", None, None),
        card(t, Some("OPEN IN"), open_in),
        card(t, Some("TERMINAL SETTINGS"), vec![scrollback, option]),
    ]
    .spacing(scale::M)
    .into()
}

/// CONNECTIONS: per agent CLI, whether it is connected to gf, and
/// the button that connects or disconnects it, its messages included.
fn agents<'a>(t: &'a Tokens, page: &'a Page) -> Element<'a, Message> {
    use gf_agent::install::HookState;
    let mut installed = Vec::new();
    let mut missing = Vec::new();
    for row in &page.agents {
        let key = row.provider.key;
        // An agent gf no longer follows, with the hook of an older gf left
        // in its settings: only to take out.
        let legacy = gf_agent::provider::find(key).is_none();
        let (state, button): (Element<'a, Message>, Option<(&str, bool)>) = match &row.hook {
            Probe::Known(state) if legacy && state.installed() => (
                colored(
                    t,
                    say(t, "⚠ left over from an older gf: you can remove it"),
                    t.warning(),
                )
                .into(),
                Some(("Remove", false)),
            ),
            Probe::Checking => (dim(t, say(t, "checking…")).into(), None),
            Probe::Known(HookState::Broken(_)) => (
                colored(
                    t,
                    say(t, "⚠ connected, but it cannot report to gf: press Update"),
                    t.warning(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Disabled(_)) => (
                colored(
                    t,
                    say(
                        t,
                        "⚠ connected, but its settings turn it off (disableAllHooks)",
                    ),
                    t.warning(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) if !row.found => (
                colored(
                    t,
                    say(
                        t,
                        &format!("⚠ connected, but {} is not installed", row.provider.name),
                    ),
                    t.warning(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) if row.without_messages() => (
                colored(
                    t,
                    say(
                        t,
                        "⚠ connected · cannot message other agents yet: press Update",
                    ),
                    t.warning(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) if row.without_limits() => (
                colored(
                    t,
                    say(t, "● connected · plan usage refreshes every 10 min"),
                    t.success(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) => (
                colored(t, say(t, "● connected"), t.success()).into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Outdated(_)) => (
                colored(
                    t,
                    say(t, "⚠ connected with an outdated setup: press Update"),
                    t.warning(),
                )
                .into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(_) if !row.found => (
                dim(
                    t,
                    say(
                        t,
                        &format!("not connected · {} is not installed", row.provider.name),
                    ),
                )
                .into(),
                // An alias or a folder off gf's PATH may hold it.
                Some(("Connect", true)),
            ),
            Probe::Known(_) => (
                dim(t, say(t, "○ not connected")).into(),
                Some(("Connect", true)),
            ),
            Probe::Failed(error) => (
                // The parser's picture of the line does not fit a row.
                colored(
                    t,
                    say(
                        t,
                        &format!(
                            "✗ cannot read its settings: {}",
                            error.lines().next().unwrap_or_default()
                        ),
                    ),
                    t.error(),
                )
                .into(),
                Some(("Connect", true)),
            ),
        };
        let absent = !row.found
            && matches!(
                row.hook,
                Probe::Known(HookState::NoFile | HookState::Absent)
            );
        let button = button.map(|(label, install)| {
            widgets::text_button(t, label, None, Some(Message::AgentHook(key, install)))
        });
        let update = row
            .incomplete()
            .then(|| widgets::text_button(t, "Update", None, Some(Message::AgentHook(key, true))));
        let mut file = say(
            t,
            &format!("settings file: {}", widgets::format::tilde(&row.file)),
        );
        if let Some(after) = row.after_install
            && row.connected()
        {
            file.push_str(" · ");
            file.push_str(after);
        }
        let warning = row.additional_hook_file.as_ref().map(|path| {
            colored(
                t,
                format!(
                    "⚠ {} also loads gf from {}",
                    row.provider.name,
                    widgets::format::tilde(path)
                ),
                t.warning(),
            )
        });
        let failed = page
            .failures
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, why)| colored(t, say(t, &format!("✗ last try failed: {why}")), t.error()));
        let name = row![
            widgets::agent_logo(t, key),
            if absent {
                dim(t, row.provider.name)
            } else {
                mono(t, row.provider.name)
            }
        ]
        .spacing(scale::S)
        .align_y(Alignment::Center);
        let buttons = row![].push(update).push(button).spacing(scale::M);
        let head = row![
            column![name, state, dim(t, file)]
                .push(warning)
                .push(failed)
                .spacing(scale::XXS)
                .width(Length::Fill),
            buttons
        ]
        .spacing(scale::L)
        .align_y(Alignment::Center);
        let mut details = column![head].spacing(scale::XS);
        if !legacy {
            details = details.push(messages_line(t, row));
        }
        if absent {
            missing.push(details.into());
        } else {
            installed.push(details.into());
        }
    }
    let mut col = Column::new()
        .spacing(scale::M)
        .push(heading(t, "CONNECTIONS", None, None))
        .push(dim(
            t,
            say(
                t,
                "connected AI agents show in gf what they are doing and can message each other",
            ),
        ));
    if !installed.is_empty() {
        col = col.push(card(t, None, installed));
    }
    if !missing.is_empty() {
        col = col.push(card(t, Some("NOT INSTALLED"), missing));
    }
    col.into()
}

/// AGENTS: what is wrong with an agent's messages to the others, if
/// anything. They are on and off with its hook.
fn messages_line<'a>(t: &'a Tokens, row: &'a AgentRow) -> Option<Element<'a, Message>> {
    use gf_agent::register::ServerState;
    let key = row.provider.key;
    let (text, button) = match (&row.messages, row.connected()) {
        (Probe::Known(ServerState::Taken), true) => (
            "⚠ cannot message other agents: its settings have another tool server named gf"
                .to_owned(),
            None,
        ),
        (Probe::Failed(error), true) => (
            format!("⚠ cannot message other agents: {error}"),
            Some(("Try again", true)),
        ),
        (Probe::Known(ServerState::Unallowed(_)), true) => (
            "⚠ it may ask your permission each time it uses gf: press Allow to stop that"
                .to_owned(),
            Some(("Allow", true)),
        ),
        (Probe::Known(state), false) if state.registered() => (
            "⚠ gf is still listed in its settings".to_owned(),
            Some(("Remove", false)),
        ),
        _ => return None,
    };
    let button = button.map(|(label, install)| {
        widgets::text_button(t, label, None, Some(Message::AgentHook(key, install)))
    });
    let line = row![colored(t, text, t.warning()), space().width(Length::Fill)]
        .push(button)
        .spacing(scale::M)
        .align_y(Alignment::Center);
    Some(line.into())
}

/// A git program as shown: `~/…` for a path, the bare name as is.
fn git_label(program: &str) -> String {
    let path = Path::new(program);
    if path.is_absolute() {
        widgets::format::tilde(path)
    } else {
        program.to_owned()
    }
}

/// The groups the shortcuts are listed in, in this order.
const KEY_GROUPS: &[(&str, &[Action])] = &[
    (
        "REPOSITORIES & TABS",
        &[
            Action::Open,
            Action::TabList,
            Action::CloseTab,
            Action::Refresh,
            Action::OpenInEditor,
        ],
    ),
    (
        "PANELS & VIEWS",
        &[
            Action::FocusPrompt,
            Action::ToggleLog,
            Action::ToggleHistory,
            Action::ToggleRefs,
            Action::RefsMode,
            Action::ToggleLocal,
        ],
    ),
    (
        "FIND",
        &[
            Action::FindInFile,
            Action::ReplaceInFile,
            Action::FindInFiles,
            Action::BlameInViewer,
        ],
    ),
    ("OTHER", &[Action::Requests, Action::New, Action::Settings]),
];

/// Whether `action` is what `filter` looks for: by what it does or by its
/// key, as drawn.
fn key_matches(action: Action, keymap: &Keymap, filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    let key = keymap.chord(action).map_or_else(String::new, |chord| {
        crate::platform::keys::as_is(chord.label().into()).to_lowercase()
    });
    action.title().to_lowercase().contains(&filter) || key.contains(&filter)
}

fn keys<'a>(t: &'a Tokens, page: &'a Page, keymap: &Keymap) -> Element<'a, Message> {
    let moved = crate::keymap::ACTIONS
        .iter()
        .any(|&a| keymap.chord(a) != Some(a.default_chord()));
    let reset_all =
        moved.then(|| widgets::text_button(t, "Reset all", None, Some(Message::ResetAllKeys)));
    let search = iced::widget::text_input("Search by action or key", &page.key_filter)
        .id(KEY_FILTER_ID)
        .on_input(Message::KeyFilter)
        .font(widgets::text_font(t))
        .size(t.font_size)
        .padding(t.field_pad())
        .style(style::field_input(t));
    let mut col = Column::new()
        .spacing(scale::M)
        .push(heading(t, "KEYBOARD", None, reset_all))
        .push(crate::widgets::withhold::withhold(search))
        .push(dim(
            t,
            "To change a shortcut, click its key, then press the new one with ⌘ · ⎋ cancels",
        ));
    let mut found = false;
    for &(title, actions) in KEY_GROUPS {
        let rows: Vec<_> = actions
            .iter()
            .filter(|&&action| {
                page.capturing == Some(action) || key_matches(action, keymap, &page.key_filter)
            })
            .map(|&action| key_row(t, page, keymap, action))
            .collect();
        if !rows.is_empty() {
            found = true;
            col = col.push(card(t, Some(title), rows));
        }
    }
    if !found {
        col = col.push(dim(t, "No shortcut matches your search."));
    }
    col.push(dim(
        t,
        "⌘C ⌘A ⌘Z ⌘Q ⌘1–9 ⌘G ⌘[ ⌘] and the terminal key cannot be changed.",
    ))
    .into()
}

const KEY_FILTER_ID: &str = "gf-key-filter";

/// One shortcut: its key is the button that changes it.
fn key_row<'a>(
    t: &'a Tokens,
    page: &'a Page,
    keymap: &Keymap,
    action: Action,
) -> Element<'a, Message> {
    let default = action.default_chord();
    let now = keymap.chord(action);
    let moved = now != Some(default);
    let capturing = page.capturing == Some(action);
    let mut about = Column::new().spacing(scale::XXS);
    // The default, named as is (not as the key it moved to).
    if moved {
        about = about.push(widgets::dim_as_is(
            t,
            format!("default {}", default.label()),
        ));
    }
    if capturing && let Some(error) = &page.capture_error {
        about = about.push(colored(t, format!("✗ {error}"), t.error()));
    }
    let about = (moved || capturing).then(|| about.into());
    let control: Element<'a, Message> = if capturing {
        row![
            colored(t, "press keys…", t.accent()),
            widgets::text_button(t, "Cancel", None, Some(Message::CancelKey)),
        ]
        .spacing(scale::M)
        .align_y(Alignment::Center)
        .into()
    } else {
        // Written as its default: drawn as the key it is on now (or —).
        let key = if now.is_some() {
            colored(t, default.label(), t.accent())
        } else {
            colored(t, "— no key", t.warning())
        };
        let key = button(key)
            .padding(t.pad(2.0, 8.0))
            .style(style::text_button(t, t.accent()))
            .on_press(Message::ChangeKey(action));
        let reset =
            moved.then(|| widgets::ghost_button(t, "Reset", None, Some(Message::ResetKey(action))));
        row![]
            .push(reset)
            .push(widgets::tip(t, key, "change".into()))
            .spacing(scale::M)
            .align_y(Alignment::Center)
            .into()
    };
    setting(t, action.title(), about, Some(control))
}

/// GENERAL's confirmations: what is no longer asked about.
fn confirmations<'a>(t: &'a Tokens, settings: &'a Settings) -> Element<'a, Message> {
    let skipped = &settings.confirm.skip;
    let all = (!skipped.is_empty())
        .then(|| widgets::text_button(t, "Ask again for all", None, Some(Message::AskAgainAll)));
    let state: Element<'a, Message> = if skipped.is_empty() {
        colored(t, say(t, "✓ gf asks every time"), t.success()).into()
    } else {
        dim(t, say(t, "the actions below run without asking")).into()
    };
    let about = column![
        dim(
            t,
            "gf asks before it changes your repository, unless you tick \"don't ask again\". It always asks before deleting.",
        ),
        state,
    ]
    .spacing(scale::XXS);
    let mut rows = vec![setting(
        t,
        "confirm before changes",
        Some(about.into()),
        all,
    )];
    for (i, key) in skipped.iter().enumerate() {
        rows.push(setting(
            t,
            &crate::app::confirm_label(key),
            note(t, "runs without asking"),
            Some(widgets::text_button(
                t,
                "Ask again",
                None,
                Some(Message::AskAgain(i)),
            )),
        ));
    }
    card(t, Some("CONFIRMATIONS"), rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_tooltip_gives_each_repository_its_own_line() {
        let mut list = RepositoryList::default();
        list.add(Path::new("first/.git"), "first");
        list.add(Path::new("first/.git"), "first-worktree");
        list.add(Path::new("second/.git"), "second");
        list.add(Path::new("third/.git"), "third");
        assert_eq!(list.seen.len(), 3);
        assert_eq!(list.first, "first");
        assert_eq!(list.tooltip, "first\nsecond\nthird");
    }

    #[test]
    fn sections_are_numbered_in_the_order_listed() {
        assert_eq!(Section::nth(0), Some(Section::General));
        assert_eq!(Section::nth(4), Some(Section::Git));
        assert_eq!(Section::nth(8), Some(Section::Jira));
        assert_eq!(Section::nth(9), None);
    }

    #[test]
    fn every_shortcut_is_listed_once() {
        let listed: Vec<Action> = KEY_GROUPS
            .iter()
            .flat_map(|(_, a)| a.iter().copied())
            .collect();
        assert_eq!(listed.len(), crate::keymap::ACTIONS.len());
        for action in crate::keymap::ACTIONS {
            assert!(listed.contains(action), "{action:?}");
        }
    }

    #[test]
    fn shortcuts_are_found_by_name_and_by_key() {
        let keymap = Keymap::default();
        assert!(key_matches(Action::ToggleLog, &keymap, "Command LOG"));
        let key = crate::platform::keys::as_is("⌘J".into()).into_owned();
        assert!(key_matches(Action::ToggleLog, &keymap, &key));
        assert!(!key_matches(Action::Open, &keymap, "command log"));
    }
}
