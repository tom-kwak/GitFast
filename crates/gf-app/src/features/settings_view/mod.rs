//! App-wide preferences: a section list on the left (↑/↓, ⌘1–⌘8) and the
//! chosen section on the right.
//!
//! ACCOUNTS shows saved HTTPS logins and the servers used by open
//! repositories. SSH remotes use the user's SSH setup. The other sections make the
//! `:` prompt settings (`:theme`, `:editor`,
//! `:confirm reset`) clickable.

mod appearance;
pub mod roles;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gf_config::{DEFAULT_CLONE_ROOT, JiraSettings, Settings};
use gf_hosting::Account;
use iced::widget::{Column, Row, button, column, container, row, space};
use iced::{Alignment, Element, Length, Padding};

use crate::keymap::{ACTIONS, Action, Keymap};
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, mono};

/// Smallest and largest font size offered.
pub const FONT_SIZES: std::ops::RangeInclusive<u16> = 10..=20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Accounts,
    Appearance,
    Tools,
    Agents,
    Confirmations,
    Keys,
    Integrations,
    Version,
}

impl Section {
    pub const ALL: [Self; 8] = [
        Self::Accounts,
        Self::Appearance,
        Self::Tools,
        Self::Agents,
        Self::Confirmations,
        Self::Keys,
        Self::Integrations,
        Self::Version,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Accounts => "ACCOUNTS",
            Self::Appearance => "APPEARANCE",
            Self::Tools => "TOOLS",
            Self::Agents => "AGENTS",
            Self::Keys => "KEYS",
            Self::Confirmations => "CONFIRMATIONS",
            Self::Integrations => "INTEGRATIONS",
            Self::Version => "VERSION",
        }
    }

    /// The `n`th section (0-based), for ⌘1–⌘8.
    pub fn nth(n: usize) -> Option<Self> {
        Self::ALL.get(n).copied()
    }

    /// The one above (`back`) or below; stays at either end.
    pub fn step(self, back: bool) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        let next = if back {
            i.saturating_sub(1)
        } else {
            (i + 1).min(Self::ALL.len() - 1)
        };
        Self::ALL[next]
    }
}

/// What AGENTS shows (←/→).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentTab {
    /// Each agent CLI, and whether it is connected to gf.
    #[default]
    Connections,
    /// What an agent can be started as.
    Roles,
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
    /// KEYS: the shortcut waiting for its new key to be pressed.
    pub capturing: Option<Action>,
    /// Why the key pressed for it was not taken.
    pub capture_error: Option<String>,
    /// TOOLS: the editor list is dropped down.
    pub editor_open: bool,
    /// Why the editor did not open (shown under its row until a pick).
    pub editor_error: Option<String>,
    /// AGENTS: each agent and whether gf's hook is in its settings.
    pub agents: Vec<AgentRow>,
    /// AGENTS: the tab shown; it stays while other sections are.
    pub agent_tab: AgentTab,
    /// AGENTS: what an agent can be started as.
    pub roles: roles::State,
}

/// AGENTS: one agent CLI.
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
        matches!(self.hook, Probe::Known(HookState::Outdated(_)))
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
        self.outdated() || self.without_messages() || self.without_limits()
    }

    /// It reports to gf, but not the limits of its plan while it is used.
    pub fn without_limits(&self) -> bool {
        self.found && self.connected() && self.line.open()
    }
}

impl Page {
    pub fn shows_roles(&self) -> bool {
        self.section == Section::Agents && self.agent_tab == AgentTab::Roles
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
        UpdateStatus::Unknown => dim(t, "not checked yet").into(),
        UpdateStatus::Checking => dim(t, "checking…").into(),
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
            .spacing(6),
            format!("gf {} is the newest version", env!("CARGO_PKG_VERSION")),
        ),
        UpdateStatus::Out(version) => widgets::tip(
            t,
            colored(t, format!("↑ gf {version} is out"), t.accent()),
            "the ↑ button in the status line updates".into(),
        ),
        UpdateStatus::Failed(e) => {
            widgets::tip(t, colored(t, "✗ could not check", t.error()), e.clone())
        }
    }
}

/// VERSION: this gf, what the last look for a newer one found, and
/// whether gf looks by itself.
fn version<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let check = p.settings.updates.check;
    column![
        heading(t, "VERSION", None, None),
        labeled(
            t,
            "this copy",
            mono(t, concat!("gf ", env!("CARGO_PKG_VERSION")))
        ),
        labeled(
            t,
            "latest",
            row![
                update_status(t, &p.update),
                space().width(Length::Fill),
                widgets::tip(
                    t,
                    widgets::text_button(
                        t,
                        "Check for updates",
                        None,
                        (p.update != UpdateStatus::Checking).then_some(Message::CheckForUpdates),
                    ),
                    "ask GitHub now whether a newer gf is out".into(),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        ),
        labeled(
            t,
            "check by itself",
            row![
                if check {
                    mono(t, "at start and once a week")
                } else {
                    dim(t, "only when asked")
                },
                space().width(Length::Fill),
                widgets::text_button(
                    t,
                    if check { "Off" } else { "On" },
                    None,
                    Some(Message::ToggleUpdateCheck),
                ),
            ]
        ),
    ]
    .spacing(10)
    .into()
}

/// TOOLS → editor: what is chosen and what the dropdown offers.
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
    EditJira,
    DisableJira,
    SetTheme(&'static str),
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
    AgentTab(AgentTab),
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
    .spacing(8)
    .align_y(Alignment::Center);

    let section = p.page.section;
    let nav = Column::with_children(Section::ALL.iter().enumerate().map(|(i, &s)| {
        let selected = s == section;
        let label = row![
            widgets::pointer_mark(t, selected),
            mono(t, t.title(s.title())),
            space().width(Length::Fill),
            dim(t, format!("⌘{}", i + 1)),
        ]
        .spacing(6);
        widgets::list_row(t, label, selected, Message::Section(s))
    }))
    .spacing(2)
    .push(space().height(Length::Fill))
    .push(dim(t, "↑/↓ section"));

    let content: Element<'a, Message> = match section {
        Section::Accounts => accounts(t, &p),
        Section::Appearance => appearance::view(t, &p.settings.appearance, p.system_dark),
        Section::Tools => tools(t, &p),
        Section::Agents if p.page.shows_roles() => p.page.roles.view(t).map(Message::Role),
        Section::Agents => agents(t, p.page, p.settings.terminal.notifications),
        Section::Keys => keys(t, p.page, p.keymap),
        Section::Confirmations => confirmations(t, p.settings),
        Section::Integrations => integrations(t, p.jira),
        Section::Version => version(t, &p),
    };
    // The roles fill the window: their list and text scroll by themselves.
    let content = if p.page.shows_roles() {
        content
    } else {
        widgets::scroll(container(content).padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 4.0,
            left: 0.0,
        }))
    };
    // The tabs stay in place whichever is shown, and while it scrolls.
    let content = if section == Section::Agents {
        column![agent_tabs(t, p.page), content].spacing(10).into()
    } else {
        content
    };
    let body = row![
        container(nav).width(t.cols(20)).height(Length::Fill),
        vline(t),
        content,
    ]
    .spacing(12)
    .height(Length::Fixed((t.font_size * 32.0).round()));

    // gf can't do anything without git: say so above every section.
    let missing = p.git_missing.then(|| {
        colored(
            t,
            format!(
                "⚠ git was not found (`{}`). Install git, or give its path under TOOLS (⌘3), then restart gf.",
                p.git
            ),
            t.warning(),
        )
    });
    container(
        Column::new()
            .push(header)
            .extend(missing.map(Element::from))
            .push(hline(t))
            .push(body)
            .spacing(10),
    )
    .padding(Padding::from([t.gap(12.0), t.gap(16.0)]))
    .width(Length::Fill)
    .max_width(t.cols(104))
    .style(style::floating_panel(t, t.accent()))
    .into()
}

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

/// A section title with an optional note and action.
fn heading<'a>(
    t: &'a Tokens,
    title: &'a str,
    note: Option<&'a str>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut line = row![widgets::panel_title(t, title, None)]
        .spacing(10)
        .align_y(Alignment::Center);
    if let Some(note) = note {
        line = line.push(dim(t, note));
    }
    line = line.push(space().width(Length::Fill));
    if let Some(action) = action {
        line = line.push(action);
    }
    line.into()
}

/// [`heading`] of a section below another one, set apart from it.
fn next_heading<'a>(
    t: &'a Tokens,
    title: &'a str,
    note: Option<&'a str>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(heading(t, title, note, action))
        .padding(Padding {
            top: 2.0 * t.look.extra_gap,
            ..Padding::ZERO
        })
        .into()
}

/// A label column so values line up.
fn labeled<'a>(
    t: &'a Tokens,
    label: &'a str,
    value: impl Into<Element<'a, Message>>,
) -> Row<'a, Message> {
    row![
        container(dim(t, t.action(label))).width(t.cols(15)),
        value.into()
    ]
    .spacing(8)
    .align_y(Alignment::Center)
}

fn accounts<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let page = p.page;
    let accounts = &p.settings.accounts;
    let mut col = Column::new().spacing(10).push(heading(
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
                    "Check saved logins against open repositories".into(),
                ),
                widgets::text_button(
                    t,
                    "+ Add account",
                    None,
                    (!page.changing_login).then_some(Message::AddAccount)
                ),
            ]
            .spacing(6)
            .wrap()
            .into(),
        ),
    ));
    if page.changing_login {
        col = col.push(dim(t, "… updating Git credentials"));
    }
    col = col.extend(helper_notice(t, p));
    if accounts.is_empty() {
        col = col.push(dim(t, "No saved accounts."));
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
        col = col.push(next_heading(t, "OTHER HTTPS REMOTES", None, None));
        for server in others {
            col = col.push(server_card(t, page, services, server));
        }
    }
    if !page.ssh.is_empty() {
        col = col.push(next_heading(t, "SSH REMOTES", None, None));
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
                    .spacing(2),
            );
        }
    }
    col.push(dim(
        t,
        "Git's credential helper stores tokens and passwords.",
    ))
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
    container(widgets::tip(t, tag, "which service is it?".into()))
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
    .spacing(6)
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
    .spacing(6)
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
            "Server authentication unverified".into(),
        ),
        Probe::Known(AccountStatus::Verified) => widgets::tip(
            t,
            colored(t, "✓ Connected", t.success()),
            format!("Authenticated read of {checked_repository}"),
        ),
        Probe::Known(AccountStatus::Accepted) => widgets::tip(
            t,
            colored(t, "✓ Token accepted", t.success()),
            "The server's API accepted the token".into(),
        ),
        Probe::Known(AccountStatus::Missing) => colored(t, "⚠ No saved token", t.warning()).into(),
        Probe::Known(AccountStatus::Rejected) => widgets::tip(
            t,
            colored(t, "⚠ Login rejected", t.warning()),
            format!("Login rejected while reading {checked_repository}"),
        ),
        Probe::Failed(e) => dim(t, format!("? Could not check login: {e}")).into(),
    };
    let detail = column![status]
        .extend(shared_server_note(t, page, account))
        .extend(server.and_then(|server| server.repositories.view(t)))
        .push(actions)
        .spacing(2);
    column![
        top,
        container(detail).padding(Padding {
            left: t.cols(11),
            ..Padding::ZERO
        })
    ]
    .spacing(2)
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
            dim(t, format!("Git's default login for {host}")),
            format!("Remotes on {host} with no user name in the URL use {user}."),
        ));
    }
    let used = default.as_deref().map_or_else(
        || "no saved login".to_owned(),
        |other| format!("{other}'s login"),
    );
    Some(widgets::tip(
        t,
        colored(t, format!("⚠ Not Git's default for {host}"), t.warning()),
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
    .spacing(6)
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
                    dim(t, format!("Git already has a login: {user}")),
                    widgets::text_button(
                        t,
                        "Add to gf",
                        None,
                        (!changing_login).then_some(Message::AdoptLogin(account)),
                    ),
                ]
                .spacing(6)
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
        .spacing(2)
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
                format!("? Could not read Git's credential helper: {failed}"),
            )
            .into(),
        );
    }
    let warning = colored(
        t,
        format!("⚠ No credential helper for {}.", missing.join(", ")),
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
    Some(column![warning, fix].spacing(4).into())
}

fn server_label(account: &Account) -> String {
    if account.protocol == "https" {
        account.host.clone()
    } else {
        format!("{}://{}", account.protocol, account.host)
    }
}

/// `editor  [ Visual Studio Code ▾ ]` with its list dropping down over
/// the rows below, as GitHub Desktop's external editor setting.
fn editor_row<'a>(t: &'a Tokens, page: &'a Page, row_: &EditorRow) -> Element<'a, Message> {
    let open = page.editor_open;
    let arrow = if open { "▴" } else { "▾" };
    let toggle = widgets::text_button(
        t,
        &format!("{} {arrow}", row_.shown),
        None,
        Some(Message::ToggleEditors),
    );
    let base = row![toggle, space().width(Length::Fill)];
    let list = open.then(|| editor_list(t, row_.options.clone()));
    let control = widgets::dropdown::dropdown(base, list, 0.0, Message::CloseEditors);
    let indent = || space().width(t.cols(15));
    let mut col = Column::new().spacing(2);
    // Above the row: the list drops down over what is below it.
    if let Some(error) = &page.editor_error {
        col = col.push(row![indent(), colored(t, format!("⚠ {error}"), t.error())].spacing(8));
    }
    col = col
        .push(labeled(t, "editor", control))
        .push(row![indent(), dim(t, row_.note.clone())].spacing(8));
    col.into()
}

/// Columns the editors' paths are cut at in their list.
const HINT_COLS: usize = 48;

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
        .spacing(6)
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

fn integrations<'a>(
    t: &'a Tokens,
    repository: Option<(String, Option<&JiraSettings>)>,
) -> Element<'a, Message> {
    let content = column![colored(t, "Jira", t.accent())].spacing(10);
    let Some((name, jira)) = repository else {
        return content
            .push(dim(t, "Open a repository to set up Jira links."))
            .into();
    };
    let content = content.push(mono(t, name));
    match jira {
        Some(jira) => content
            .push(mono(t, jira.site().to_owned()))
            .push(dim(t, jira.projects().collect::<Vec<_>>().join(", ")))
            .push(
                jira.problem()
                    .map(|problem| colored(t, problem, t.warning())),
            )
            .push(
                row![
                    widgets::text_button(t, "Edit Jira links", None, Some(Message::EditJira)),
                    widgets::text_button(t, "Disable Jira links", None, Some(Message::DisableJira)),
                ]
                .spacing(8),
            )
            .into(),
        None => content
            .push(dim(t, "Jira links are off for this repository."))
            .push(widgets::text_button(
                t,
                "Set up Jira links",
                None,
                Some(Message::EditJira),
            ))
            .into(),
    }
}

fn tools<'a>(t: &'a Tokens, p: &Props<'a>) -> Element<'a, Message> {
    let wt = &p.settings.worktrees;
    let clone_root = p
        .settings
        .repos
        .clone_root
        .as_deref()
        .map_or_else(|| DEFAULT_CLONE_ROOT.to_owned(), widgets::format::tilde);
    let change = |m: Message| widgets::text_button(t, "Change", None, Some(m));
    let item = |label: &'a str, value: Element<'a, Message>, note: String, m: Message| {
        column![
            labeled(
                t,
                label,
                row![value, space().width(Length::Fill), change(m)].align_y(Alignment::Center)
            ),
            row![space().width(t.cols(15)), dim(t, note)].spacing(8),
        ]
        .spacing(2)
    };
    let saved_git = p
        .settings
        .git
        .executable
        .as_ref()
        .map_or_else(|| "git".to_owned(), |g| g.display().to_string());
    let git_note: Element<'a, Message> = if saved_git != p.git {
        colored(
            t,
            format!("⟳ restart gf to use {}", git_label(&saved_git)),
            t.warning(),
        )
        .into()
    } else if p.git_missing {
        colored(
            t,
            "✗ not found — install git, or give its full path",
            t.error(),
        )
        .into()
    } else if p.settings.git.executable.is_none() {
        dim(t, "git from PATH (and the usual install folders)").into()
    } else {
        dim(t, "gf runs this git for every command").into()
    };
    let git = column![
        labeled(
            t,
            "program",
            row![
                mono(t, git_label(&p.git)),
                space().width(Length::Fill),
                change(Message::EditGit)
            ]
            .align_y(Alignment::Center)
        ),
        row![space().width(t.cols(15)), git_note].spacing(8),
    ]
    .spacing(2);
    column![
        heading(t, "GIT", None, None),
        git,
        next_heading(t, "CLONE", None, Some(change(Message::EditCloneRoot))),
        row![
            // In a proportional font the label fits the others' column.
            container(dim(t, "Default workspace")).width(t.cols(if t.look.ui_font {
                15
            } else {
                19
            })),
            mono(t, clone_root),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        next_heading(t, "OPEN IN", None, None),
        editor_row(t, p.page, &p.editor),
        labeled(
            t,
            "terminal",
            mono(t, "gf terminal · in the worktree’s tab")
        ),
        next_heading(t, "NEW WORKTREES", None, None),
        column![
            labeled(
                t,
                "local files",
                row![
                    if wt.copy_included {
                        mono(t, "copy what .worktreeinclude lists")
                    } else {
                        dim(t, "not copied")
                    },
                    space().width(Length::Fill),
                    widgets::text_button(
                        t,
                        if wt.copy_included { "Off" } else { "On" },
                        None,
                        Some(Message::ToggleCopyIncluded),
                    ),
                ]
                .align_y(Alignment::Center)
            ),
            row![
                space().width(t.cols(15)),
                dim(
                    t,
                    "ignored files (.env …) the repository's .worktreeinclude lists"
                ),
            ]
            .spacing(8),
        ]
        .spacing(2),
        next_heading(t, "TERMINAL", None, None),
        item(
            "scrollback",
            mono(
                t,
                format!("{} lines", p.settings.terminal.scrollback_lines())
            )
            .into(),
            "output each shell keeps to scroll back to".into(),
            Message::EditScrollback,
        ),
        labeled(
            t,
            "option key",
            row![
                if p.settings.terminal.option_as_meta {
                    mono(t, "⌥ is Meta: ⌥B sends ESC b")
                } else {
                    dim(t, "⌥ types the layout's characters (⌥B → ∫)")
                },
                space().width(Length::Fill),
                widgets::text_button(
                    t,
                    if p.settings.terminal.option_as_meta {
                        "Off"
                    } else {
                        "On"
                    },
                    None,
                    Some(Message::ToggleOptionAsMeta),
                ),
            ]
            .align_y(Alignment::Center)
        ),
    ]
    .spacing(10)
    .into()
}

/// AGENTS: its title, its tabs and what the shown one offers.
fn agent_tabs<'a>(t: &'a Tokens, page: &'a Page) -> Element<'a, Message> {
    let tab = |label: &'static str, tab: AgentTab| {
        let current = page.agent_tab == tab;
        let label = widgets::label(t, label, if current { t.fg } else { t.dim });
        let button = button(label)
            .padding(t.pad(2.0, 8.0))
            .style(style::code_tab(t, t.accent(), current))
            .on_press(Message::AgentTab(tab));
        widgets::tip(t, button, "←/→".into())
    };
    let tabs = row![
        tab("Connections", AgentTab::Connections),
        tab("Roles", AgentTab::Roles),
    ]
    .spacing(4);
    let new = page
        .shows_roles()
        .then(|| page.roles.new_button(t).map(Message::Role));
    row![
        widgets::panel_title(t, "AGENTS", None),
        tabs,
        space().width(Length::Fill),
        new,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// AGENTS: per agent CLI, whether it is connected to gf, and
/// the button that connects or disconnects it, its messages included.
fn agents<'a>(t: &'a Tokens, page: &'a Page, notify: bool) -> Element<'a, Message> {
    use gf_agent::install::HookState;
    let mut col = Column::new().spacing(10).push(dim(
        t,
        "agents in gf's terminals show what they do and write to each other",
    ));
    for row in &page.agents {
        let key = row.provider.key;
        // An agent gf no longer follows, with the hook of an older gf left
        // in its settings: only to take out.
        let legacy = gf_agent::provider::find(key).is_none();
        let (state, button): (Element<'a, Message>, Option<(&str, bool)>) = match &row.hook {
            Probe::Known(HookState::Installed(_) | HookState::Outdated(_)) if legacy => (
                colored(t, "⚠ old gf hook, no longer used", t.warning()).into(),
                Some(("Remove", false)),
            ),
            Probe::Checking => (dim(t, "checking…").into(), None),
            Probe::Known(HookState::Installed(_)) if row.without_messages() => (
                colored(t, "⚠ connected · no messages yet", t.warning()).into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) if row.without_limits() => (
                colored(t, "● connected · usage limits every 10m", t.success()).into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Installed(_)) => (
                colored(t, "● connected", t.success()).into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(HookState::Outdated(_)) => (
                colored(t, "⚠ connected · hook of an older gf", t.warning()).into(),
                Some(("Disconnect", false)),
            ),
            Probe::Known(_) if !row.found => (
                dim(
                    t,
                    format!("not connected · {} not found", row.provider.name),
                )
                .into(),
                Some(("Connect", true)),
            ),
            Probe::Known(_) => (dim(t, "○ not connected").into(), Some(("Connect", true))),
            Probe::Failed(error) => (
                colored(t, format!("✗ {error}"), t.error()).into(),
                Some(("Connect", true)),
            ),
        };
        let button = button.map(|(label, install)| {
            widgets::text_button(t, label, None, Some(Message::AgentHook(key, install)))
        });
        let update = row
            .incomplete()
            .then(|| widgets::text_button(t, "Update", None, Some(Message::AgentHook(key, true))));
        let mut note = format!("in {}", widgets::format::tilde(&row.file));
        if let Some(after) = row.after_install
            && row.connected()
        {
            note.push_str(" · ");
            note.push_str(after);
        }
        let warning = row.additional_hook_file.as_ref().map(|path| {
            row![
                space().width(t.cols(15)),
                colored(
                    t,
                    format!(
                        "⚠ {} also loads a gf hook from {}",
                        row.provider.name,
                        widgets::format::tilde(path)
                    ),
                    t.warning(),
                ),
            ]
        });
        let mut details = column![
            row![
                container(
                    row![widgets::agent_logo(t, key), dim(t, key)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .width(t.cols(15)),
                row![state, space().width(Length::Fill)]
                    .push(update)
                    .push(button)
                    .spacing(8)
                    .align_y(Alignment::Center),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![space().width(t.cols(15)), dim(t, note)].spacing(8),
        ]
        .spacing(2);
        if let Some(warning) = warning {
            details = details.push(warning);
        }
        if !legacy {
            details = details.push(messages_line(t, row));
        }
        col = col.push(details);
    }
    if crate::platform::notify::AVAILABLE {
        col = col.push(notifications(t, notify));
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
            "⚠ no messages between agents: another MCP server is named gf".to_owned(),
            None,
        ),
        (Probe::Failed(error), true) => (
            format!("⚠ no messages between agents: {error}"),
            Some(("Try again", true)),
        ),
        (Probe::Known(ServerState::Unallowed(_)), true) => (
            "⚠ its settings do not allow gf's tools: it may ask you about each".to_owned(),
            Some(("Allow", true)),
        ),
        (Probe::Known(state), false) if state.registered() => (
            "⚠ gf's MCP server is still in its settings".to_owned(),
            Some(("Remove", false)),
        ),
        _ => return None,
    };
    let button = button.map(|(label, install)| {
        widgets::text_button(t, label, None, Some(Message::AgentHook(key, install)))
    });
    let line = row![
        space().width(t.cols(15)),
        row![colored(t, text, t.warning()), space().width(Length::Fill)]
            .push(button)
            .spacing(8)
            .align_y(Alignment::Center),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    Some(line.into())
}

/// AGENTS: whether the system notifies the user of an agent.
fn notifications(t: &Tokens, on: bool) -> Element<'_, Message> {
    column![
        next_heading(
            t,
            "NOTIFICATIONS",
            Some("while gf is in the background"),
            None,
        ),
        column![
            labeled(
                t,
                "agents",
                row![
                    if on {
                        colored(t, "● on", t.success())
                    } else {
                        dim(t, "○ off")
                    },
                    space().width(Length::Fill),
                    widgets::text_button(
                        t,
                        if on { "Disable" } else { "Enable" },
                        None,
                        Some(Message::ToggleNotifications),
                    ),
                ]
                .align_y(Alignment::Center)
            ),
            row![
                space().width(t.cols(15)),
                dim(
                    t,
                    if on {
                        "when one needs an answer or finishes a long turn"
                    } else {
                        "the Dock icon still bounces"
                    }
                ),
            ]
            .spacing(8),
        ]
        .spacing(2),
    ]
    .spacing(10)
    .into()
}

fn keys<'a>(t: &'a Tokens, page: &'a Page, keymap: &Keymap) -> Element<'a, Message> {
    let moved = ACTIONS
        .iter()
        .any(|&a| keymap.chord(a) != Some(a.default_chord()));
    let reset_all =
        moved.then(|| widgets::text_button(t, "Reset all", None, Some(Message::ResetAllKeys)));
    let mut col = Column::new().spacing(6).push(heading(
        t,
        "KEYS",
        Some("Change, then press ⌘ and a key · ⎋ cancels"),
        reset_all,
    ));
    for &action in ACTIONS {
        let default = action.default_chord();
        let now = keymap.chord(action);
        // Written as its default: drawn as the key it is on now (or —).
        let key: Element<'a, Message> = if page.capturing == Some(action) {
            colored(t, "press keys…", t.accent()).into()
        } else if now.is_some() {
            colored(t, default.label(), t.accent()).into()
        } else {
            colored(t, "— no key", t.warning()).into()
        };
        let moved = now != Some(default);
        let buttons = if page.capturing == Some(action) {
            row![widgets::text_button(
                t,
                "Cancel",
                None,
                Some(Message::CancelKey)
            )]
        } else {
            row![widgets::text_button(
                t,
                "Change",
                None,
                Some(Message::ChangeKey(action))
            )]
            .push(widgets::text_button(
                t,
                "Reset",
                None,
                moved.then_some(Message::ResetKey(action)),
            ))
        };
        // The default, named as is (not as the key it moved to).
        let note: Element<'a, Message> = if moved {
            widgets::dim_as_is(t, format!("default {}", default.label())).into()
        } else {
            space().into()
        };
        col = col.push(
            row![
                container(mono(t, action.title())).width(t.cols(28)),
                container(key).width(t.cols(12)),
                container(note).width(t.cols(11)),
                space().width(Length::Fill),
                buttons.spacing(6),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if page.capturing == Some(action)
            && let Some(error) = &page.capture_error
        {
            col = col.push(
                row![
                    space().width(t.cols(28)),
                    colored(t, format!("✗ {error}"), t.error())
                ]
                .spacing(8),
            );
        }
    }
    col.push(dim(
        t,
        "⌘C ⌘A ⌘Z ⌘Q ⌘1–9 ⌘G ⌘[ ⌘] and the terminal key stay as they are.",
    ))
    .into()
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

fn confirmations<'a>(t: &'a Tokens, settings: &'a Settings) -> Element<'a, Message> {
    let skipped = &settings.confirm.skip;
    let action = (!skipped.is_empty())
        .then(|| widgets::text_button(t, "Ask again for all", None, Some(Message::AskAgainAll)));
    let mut col = Column::new()
        .spacing(10)
        .push(heading(t, "CONFIRMATIONS", None, action))
        .push(dim(
            t,
            "Changes ask before they run until you tick \"don't ask again\". Deletions always ask.",
        ));
    if skipped.is_empty() {
        col = col.push(colored(t, "✓ every change asks first", t.success()));
    }
    for (i, key) in skipped.iter().enumerate() {
        col = col.push(
            row![
                dim(t, "not asking before"),
                mono(t, key.replace('-', " ")),
                space().width(Length::Fill),
                widgets::text_button(t, "Ask again", None, Some(Message::AskAgain(i))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    col.into()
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
    fn sections_step_and_stop_at_the_ends() {
        assert_eq!(Section::Accounts.step(true), Section::Accounts);
        assert_eq!(Section::Accounts.step(false), Section::Appearance);
        assert_eq!(Section::Keys.step(false), Section::Integrations);
        assert_eq!(Section::Integrations.step(false), Section::Version);
        assert_eq!(Section::Version.step(false), Section::Version);
        assert_eq!(Section::nth(3), Some(Section::Agents));
        assert_eq!(Section::nth(4), Some(Section::Confirmations));
        assert_eq!(Section::nth(5), Some(Section::Keys));
        assert_eq!(Section::nth(6), Some(Section::Integrations));
        assert_eq!(Section::nth(7), Some(Section::Version));
        assert_eq!(Section::nth(8), None);
    }
}
