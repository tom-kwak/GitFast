//! User settings persisted as TOML (`settings.toml` in the config dir).
//!
//! Every field has a default and unknown keys are ignored, so files written
//! by older or newer versions of gf always load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gf_core::{GfError, IoResultExt, Result};
use gf_hosting::Account;
use serde::{Deserialize, Serialize};

/// Maximum number of remembered recent repositories.
const MAX_RECENT: usize = 100;

/// Default parent folder for repositories cloned from the open window.
pub const DEFAULT_CLONE_ROOT: &str = "~/gf-workspace";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub confirm: ConfirmSettings,
    pub git: GitSettings,
    pub repos: RepoSettings,
    /// Explicit Jira links, keyed by the shared Git directory of a repository.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub jira: BTreeMap<PathBuf, crate::JiraSettings>,
    pub worktrees: WorktreeSettings,
    pub terminal: TerminalSettings,
    pub editor: EditorSettings,
    /// HTTPS accounts added in gf. Only
    /// who and where: the token lives in git's credential helper.
    pub accounts: Vec<Account>,
    /// Hosting service picked by hand for a host (`git.example.com` →
    /// `gitlab`), where its name does not tell. Guessed from the name
    /// otherwise.
    pub services: BTreeMap<String, String>,
    /// Who asks for a project's pull or merge requests, where several
    /// accounts are saved for its server (`github.com/owner/name` → user).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_accounts: BTreeMap<String, String>,
    /// Shortcuts moved from their default key: action name (`open`,
    /// `refresh`, …) → key in mac glyphs (`⌘⇧O`). See `gf-app`'s keymap.
    pub keys: BTreeMap<String, String>,
    pub updates: UpdateSettings,
    /// The agent roles the user saved. Only gf-app's role module reads or
    /// writes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<SavedRole>,
}

/// An agent role the user saved: a name and the instructions the agent gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRole {
    /// Never changes: sessions remember their role by it.
    pub id: String,
    pub name: String,
    pub instructions: String,
}

/// New versions of gf (Settings → VERSION).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Ask GitHub for a newer release at start and once a week while it runs, and
    /// show it in the status line. Nothing is downloaded until asked.
    pub check: bool,
    /// When GitHub last answered a check (seconds since the Unix epoch):
    /// the weekly check counts from it, across restarts and sleep.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check: Option<u64>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check: true,
            last_check: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// Theme preset name (see `gf-app` theme presets).
    pub theme: String,
    /// Base font size in points.
    pub font_size: u16,
    /// Show the command log panel.
    pub show_command_log: bool,
    /// Show the refs sidebar (left).
    pub show_refs: bool,
    /// Show the commit list in History mode.
    pub show_history: bool,
    /// Width of the file list beside the diff, in character columns; the
    /// same in HISTORY and WORKING TREE. Dragged with the divider.
    pub list_cols: f32,
    /// Width of the refs panel (left), in character columns; the same in
    /// REFS and WORKTREES. Dragged with the divider.
    pub refs_cols: f32,
    /// Share of the HISTORY mode's height the commit list takes; the
    /// commit's changes get the rest. Dragged with the divider.
    pub history_share: f32,
    /// Preferred terminal panel height in font-size units.
    pub terminal_height: f32,
    /// The list of shells beside the terminal is narrowed to each shell's
    /// mark (its name on hover), leaving the width to the shells.
    pub terminal_list_narrow: bool,
    /// The terminal shows in the main area as its own TERMINAL tab (the
    /// default) or, moved there with ⇧F12, in the bottom panel; every
    /// repository tab follows it.
    pub terminal_in_tab: bool,
    /// Directory tree in the working tree's changes list.
    pub working_tree_dirs: bool,
    /// Directory tree in the history commit's file list.
    pub history_file_dirs: bool,
    /// The refs panel shows the worktrees view instead of the refs (⌘⇧B).
    pub worktrees_view: bool,
}

/// Default width of the file list beside the diff (character columns).
pub const DEFAULT_LIST_COLS: f32 = 34.0;

/// Default width of the refs panel (character columns).
pub const DEFAULT_REFS_COLS: f32 = 42.0;

/// Default share of the HISTORY mode's height the commit list takes.
pub const DEFAULT_HISTORY_SHARE: f32 = 0.6;

/// Maps theme names saved by older versions to the current names. The removed
/// Dracula theme becomes Classic Dark, the dark theme with the same look.
pub fn canonical_theme_name(name: &str) -> &str {
    match name {
        "gf-dark" | "cd-dark" | "claude-dark" | "dracula" => "dark",
        "gf-light" | "cd-light" | "claude-light" => "light",
        _ => name,
    }
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "studio".into(),
            font_size: 13,
            show_command_log: false,
            show_refs: true,
            show_history: true,
            list_cols: DEFAULT_LIST_COLS,
            refs_cols: DEFAULT_REFS_COLS,
            history_share: DEFAULT_HISTORY_SHARE,
            terminal_height: 14.0,
            terminal_list_narrow: false,
            terminal_in_tab: true,
            working_tree_dirs: false,
            history_file_dirs: true,
            worktrees_view: false,
        }
    }
}

/// Confirmations the user chose to skip ("don't ask again"). Only
/// change-type confirmations can be skipped; deletions always ask.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfirmSettings {
    pub skip: Vec<String>,
}

impl ConfirmSettings {
    pub fn is_skipped(&self, key: &str) -> bool {
        self.skip.iter().any(|k| k == key)
    }

    pub fn skip(&mut self, key: &str) {
        if !self.is_skipped(key) {
            self.skip.push(key.to_owned());
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitSettings {
    /// Explicit git executable; `None` uses `git` from `PATH`.
    pub executable: Option<PathBuf>,
    /// Fetch in-process with gix instead of `git fetch` (falls back to git
    /// for anything gix does not handle). Off by default; `:gix-fetch on`.
    pub gix_fetch: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoSettings {
    /// Parent folder for new clones. An unset value uses [`DEFAULT_CLONE_ROOT`].
    pub clone_root: Option<PathBuf>,
    /// Most recently opened first.
    pub recent: Vec<PathBuf>,
    /// Tabs open when the app last quit, restored on start.
    pub open: Vec<PathBuf>,
    /// Index into `open` of the active tab.
    pub active: Option<usize>,
}

/// The external editor repositories, worktrees and files open in (⌘⇧A),
/// as GitHub Desktop's "External editor" setting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    /// An installed editor's name as gf lists it (`Visual Studio Code`),
    /// or a command line (`code -n`, `subl %TARGET_PATH%`): the path
    /// replaces `%TARGET_PATH%`, else it goes last. Empty: the first
    /// editor gf finds installed. `:editor <name or command>` changes it.
    pub app: String,
    /// Where the editor named in `app` is, in place of where gf found it
    /// (an `.app` bundle on macOS, the program elsewhere). `None`: where
    /// it was found. Cleared when another editor is picked.
    pub path: Option<PathBuf>,
}

/// The editor command gf used to save by default; an older settings file
/// holding it means "not chosen", which now finds the installed editor.
const OLD_DEFAULT_EDITOR: &str = "code";

/// The shells in a repository tab's terminal panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// Lines of output each shell keeps to scroll back to. Read through
    /// [`TerminalSettings::scrollback_lines`], which keeps it in range.
    pub scrollback: usize,
    /// [`OLD_DEFAULT_SCROLLBACK`] has been replaced in this file, so one in
    /// it now was chosen. Missing (`false`) in files saved before that.
    #[serde(default)]
    pub scrollback_raised: bool,
    /// ⌥ (Alt) + a key sends ESC and the key (a Meta key, for readline's
    /// word keys) instead of the character the layout gives it (`∫`).
    pub option_as_meta: bool,
    /// Settings → AGENTS has been shown, so the status line stops offering
    /// to connect an agent CLI that is installed but does not report to gf.
    pub agents_seen: bool,
    /// The banner that offers to connect the installed agents was closed
    /// ("not now"); the status line goes on offering it.
    pub agent_guide_closed: bool,
    /// The system notifies the user of an agent that needs an answer or
    /// finished a long turn while gf's window is behind others.
    pub notifications: bool,
    /// What 0.8.3 kept in place of [`Self::notifications`] (`off`, `asks`,
    /// `asks_and_done`); read once by [`Settings::load`], never written.
    /// The new setting has its own key because 0.8.3 cannot load a file
    /// with a boolean here.
    #[serde(skip_serializing)]
    pub agent_notices: Option<String>,
    /// The agent the user started last (its provider's key): a new session
    /// is offered with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_agent: Option<String>,
}

/// Default scrollback of a shell, in lines.
pub const DEFAULT_SCROLLBACK: usize = 10_000;
/// The default up to 0.8.0. Saving any setting wrote it to the file, so
/// there it means "not chosen".
const OLD_DEFAULT_SCROLLBACK: usize = 1_000;
/// The fewest and most scrollback lines a shell keeps.
pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<usize> = 100..=100_000;

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            scrollback: DEFAULT_SCROLLBACK,
            scrollback_raised: true,
            option_as_meta: false,
            agents_seen: false,
            agent_guide_closed: false,
            notifications: true,
            agent_notices: None,
            last_agent: None,
        }
    }
}

impl TerminalSettings {
    /// [`Self::scrollback`] within [`SCROLLBACK_RANGE`] (a hand-edited file
    /// may hold anything).
    pub fn scrollback_lines(&self) -> usize {
        self.scrollback
            .clamp(*SCROLLBACK_RANGE.start(), *SCROLLBACK_RANGE.end())
    }
}

/// The worktrees view (refs panel, ⌘⇧B). New trees always go in
/// `<repo>-worktrees/` beside the main one: a `root` that files saved by
/// 0.6.6 and older may carry is ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeSettings {
    /// Where the editor command lived before `[editor]`; read once by
    /// [`Settings::load`] and moved there, never written.
    #[serde(skip_serializing)]
    pub editor: Option<String>,
    /// Seconds between status reads of the other trees while the view is
    /// shown (their files are not watched).
    pub poll_secs: u64,
    /// Copy the git-ignored files a repository's `.worktreeinclude` lists
    /// (`.env` …) into each new worktree, as Claude Code, Conductor and
    /// other worktree tools do.
    pub copy_included: bool,
    /// The order the cards were dragged into, keyed by the shared Git
    /// directory of a repository: worktree folders as git lists them.
    /// Trees not listed (new ones) follow, main tree first, then by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub order: BTreeMap<PathBuf, Vec<PathBuf>>,
}

impl Default for WorktreeSettings {
    fn default() -> Self {
        Self {
            editor: None,
            poll_secs: 5,
            copy_included: true,
            order: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Loads settings; a missing file yields defaults.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text)
                .map(Self::migrated)
                .map_err(|e| GfError::parse("settings", format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Updates old theme names, moves the old worktree editor and
    /// notification settings and raises the old default scrollback, once.
    fn migrated(mut self) -> Self {
        let theme = canonical_theme_name(&self.appearance.theme);
        if theme != self.appearance.theme {
            self.appearance.theme = theme.to_owned();
        }
        if let Some(old) = self.worktrees.editor.take()
            && self.editor.app.is_empty()
            && old.trim() != OLD_DEFAULT_EDITOR
        {
            self.editor.app = old.trim().to_owned();
        }
        if !std::mem::replace(&mut self.terminal.scrollback_raised, true)
            && self.terminal.scrollback == OLD_DEFAULT_SCROLLBACK
        {
            self.terminal.scrollback = DEFAULT_SCROLLBACK;
        }
        if let Some(old) = self.terminal.agent_notices.take() {
            self.terminal.notifications = old != "off";
        }
        self
    }

    /// Writes atomically (temp file + rename) so a crash never leaves a
    /// half-written settings file behind.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| GfError::Other(format!("serializing settings: {e}")))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).at(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).at(&tmp)?;
        std::fs::rename(&tmp, path).at(path)?;
        Ok(())
    }

    /// Remembers each user separately and keeps the order when a token is updated.
    pub fn remember_account(&mut self, account: Account) {
        if !self.accounts.contains(&account) {
            self.accounts.push(account);
        }
    }

    /// Remembers the hosting service picked for `host`; `None` forgets it
    /// (back to guessing from the name).
    pub fn set_service(&mut self, host: &str, service: Option<&str>) {
        match service {
            Some(service) => {
                self.services.insert(host.to_owned(), service.to_owned());
            }
            None => {
                self.services.remove(host);
            }
        }
    }

    /// Moves `path` to the front of the recent list.
    pub fn remember_repo(&mut self, path: &Path) {
        let recent = &mut self.repos.recent;
        recent.retain(|p| p != path);
        recent.insert(0, path.to_path_buf());
        recent.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_terminal_app_is_ignored_and_other_worktree_settings_survive() {
        let settings: Settings =
            toml::from_str("[worktrees]\nterminal = 'iTerm'\neditor = 'cursor'\npoll_secs = 12")
                .map(Settings::migrated)
                .expect("older settings");
        assert_eq!(settings.editor.app, "cursor");
        assert_eq!(settings.worktrees.poll_secs, 12);
        let saved = toml::to_string(&settings).expect("save settings");
        assert!(!saved.lines().any(|line| line.starts_with("terminal =")));
        assert!(!saved.contains("[worktrees]\neditor"), "{saved}");
    }

    #[test]
    fn the_old_default_editor_means_none_was_chosen() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "[worktrees]\neditor = 'code'\n").expect("write");
        assert_eq!(Settings::load(&path).expect("load").editor.app, "");
        // A choice made in `[editor]` wins over the old place.
        std::fs::write(
            &path,
            "[worktrees]\neditor = 'idea'\n[editor]\napp = 'Zed'\n",
        )
        .expect("write");
        assert_eq!(Settings::load(&path).expect("load").editor.app, "Zed");
    }

    #[test]
    fn notifications_turned_off_in_an_older_gf_stay_off() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        for (old, on) in [("off", false), ("asks", true), ("asks_and_done", true)] {
            std::fs::write(&path, format!("[terminal]\nagent_notices = '{old}'\n")).expect("write");
            let settings = Settings::load(&path).expect("load");
            assert_eq!(settings.terminal.notifications, on, "{old}");
            settings.save(&path).expect("save");
            let saved = std::fs::read_to_string(&path).expect("read");
            assert!(!saved.contains("agent_notices"), "{saved}");
            assert_eq!(Settings::load(&path).expect("load again"), settings);
        }
        assert!(Settings::default().terminal.notifications);
    }

    #[test]
    fn an_incomplete_jira_entry_keeps_the_rest_of_the_settings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[repos]\nrecent = ['/a']\n[jira.'/a/.git']\nsite = 'https://team.atlassian.net'\n",
        )
        .expect("write");
        let settings = Settings::load(&path).expect("load");
        assert_eq!(settings.repos.recent, [PathBuf::from("/a")]);
        settings.save(&path).expect("save");
        assert_eq!(Settings::load(&path).expect("reload"), settings);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let s = Settings::load(&dir.path().join("nope.toml")).expect("load");
        assert_eq!(s, Settings::default());
        assert_eq!(s.appearance.theme, "studio");
    }

    #[test]
    fn update_checks_are_on_unless_turned_off() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "[updates]\n").expect("write");
        assert!(Settings::load(&path).expect("load").updates.check);
        std::fs::write(&path, "[updates]\ncheck = false\n").expect("write");
        assert!(!Settings::load(&path).expect("load").updates.check);
    }

    #[test]
    fn legacy_theme_names_load_and_save_as_the_current_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        for (old, current) in [
            ("gf-dark", "dark"),
            ("cd-dark", "dark"),
            ("claude-dark", "dark"),
            ("dracula", "dark"),
            ("gf-light", "light"),
            ("cd-light", "light"),
            ("claude-light", "light"),
            ("system", "system"),
            ("modern", "modern"),
            ("dark", "dark"),
            ("light", "light"),
            ("modern-dark", "modern-dark"),
            ("modern-light", "modern-light"),
        ] {
            std::fs::write(&path, format!("[appearance]\ntheme = '{old}'\n")).expect("write");
            let settings = Settings::load(&path).expect("load");
            assert_eq!(settings.appearance.theme, current);
            settings.save(&path).expect("save");
            let saved = std::fs::read_to_string(&path).expect("saved settings");
            assert!(saved.contains(&format!("theme = \"{current}\"")), "{saved}");
        }
    }

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cfg/settings.toml");
        let mut s = Settings::default();
        s.appearance.font_size = 15;
        s.appearance.show_command_log = true;
        s.appearance.show_history = false;
        s.appearance.terminal_in_tab = false;
        s.git.executable = Some("/opt/git/bin/git".into());
        s.repos.open = vec!["/a".into(), "/b".into()];
        s.repos.active = Some(1);
        s.repos.clone_root = Some("/clones".into());
        s.editor.app = "Cursor".into();
        s.editor.path = Some("/Volumes/Tools/Cursor.app".into());
        s.worktrees.copy_included = false;
        s.worktrees.order.insert(
            "/repo/.git".into(),
            vec!["/repo-worktrees/b".into(), "/repo".into()],
        );
        s.terminal.scrollback = 5000;
        s.accounts = vec![Account {
            protocol: "https".into(),
            host: "git.example.com:8443".into(),
            username: "me".into(),
        }];
        s.keys.insert("refresh".into(), "⌘⇧R".into());
        s.save(&path).expect("save");
        assert_eq!(Settings::load(&path).expect("load"), s);
    }

    #[test]
    fn existing_accounts_and_provider_overrides_load_unchanged() {
        let settings: Settings = toml::from_str(
            r#"
[[accounts]]
protocol = "https"
host = "git.example.com:8443"
username = "personal"

[[accounts]]
protocol = "https"
host = "git.example.com:8443"
username = "work"

[services]
"git.example.com:8443" = "gitlab"
"future.example.com" = "future-provider"
"#,
        )
        .expect("existing settings");
        assert_eq!(settings.accounts.len(), 2);
        assert_eq!(settings.accounts[0].protocol, "https");
        assert_eq!(settings.accounts[0].host, "git.example.com:8443");
        assert_eq!(settings.accounts[0].username, "personal");
        assert_eq!(settings.accounts[1].username, "work");
        assert_eq!(settings.services["git.example.com:8443"], "gitlab");
        assert_eq!(settings.services["future.example.com"], "future-provider");
    }

    #[test]
    fn partial_and_unknown_keys_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[appearance]\nfont_size = 16\nfuture_key = 1\n[unknown]\nx = 2\n\
             [worktrees]\nroot = \"/w\"\npoll_secs = 9\n",
        )
        .expect("write");
        let s = Settings::load(&path).expect("load");
        assert_eq!(s.appearance.font_size, 16);
        assert!(s.appearance.show_history);
        assert!(!s.appearance.show_command_log);
        // A file without the key opens the terminal as a tab; files saved
        // since the setting existed carry `false` for the bottom panel.
        assert!(s.appearance.terminal_in_tab);
        assert_eq!(s.appearance.theme, "studio");
        assert_eq!(s.repos.clone_root, None);
        // The folder for new worktrees is no longer a setting.
        assert_eq!(s.worktrees.poll_secs, 9);
        // Files from before the setting existed copy included files.
        assert!(s.worktrees.copy_included);
        assert_eq!(s.terminal.scrollback, DEFAULT_SCROLLBACK);
    }

    #[test]
    fn the_old_default_scrollback_is_raised_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        let load = |text: &str| {
            std::fs::write(&path, text).expect("write");
            Settings::load(&path).expect("load")
        };
        let mut s = load("[terminal]\nscrollback = 1000\n");
        assert_eq!(s.terminal.scrollback, DEFAULT_SCROLLBACK);
        assert_eq!(
            load("[terminal]\nscrollback = 3000\n").terminal.scrollback,
            3000
        );

        // Picked after that, it stays; also when it is the first setting
        // a new user changes.
        for settings in [&mut s, &mut Settings::default()] {
            settings.terminal.scrollback = 1000;
            settings.save(&path).expect("save");
            let again = Settings::load(&path).expect("load");
            assert_eq!(again.terminal.scrollback, 1000);
        }
    }

    #[test]
    fn scrollback_from_a_hand_edited_file_stays_in_range() {
        let lines = |n: usize| {
            TerminalSettings {
                scrollback: n,
                ..TerminalSettings::default()
            }
            .scrollback_lines()
        };
        assert_eq!(lines(0), 100);
        assert_eq!(lines(5000), 5000);
        assert_eq!(lines(usize::MAX), 100_000);
    }

    #[test]
    fn invalid_file_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "appearance = 3").expect("write");
        assert!(Settings::load(&path).is_err());
    }

    #[test]
    fn recent_repos_are_deduplicated_and_capped() {
        let mut s = Settings::default();
        for i in 0..MAX_RECENT + 5 {
            s.remember_repo(Path::new(&format!("/r{i}")));
        }
        s.remember_repo(Path::new("/r10"));
        assert_eq!(s.repos.recent.len(), MAX_RECENT);
        assert_eq!(s.repos.recent[0], Path::new("/r10"));
        assert_eq!(
            s.repos
                .recent
                .iter()
                .filter(|p| *p == Path::new("/r10"))
                .count(),
            1
        );
    }

    #[test]
    fn accounts_for_the_same_server_are_distinct_and_updates_keep_their_order() {
        let account = |host: &str, user: &str| Account {
            protocol: "https".into(),
            host: host.into(),
            username: user.into(),
        };
        let mut s = Settings::default();
        s.remember_account(account("github.com", "a"));
        s.remember_account(account("gitlab.com", "a"));
        s.remember_account(account("github.com", "b"));
        s.remember_account(account("github.com", "a"));
        assert_eq!(
            s.accounts,
            vec![
                account("github.com", "a"),
                account("gitlab.com", "a"),
                account("github.com", "b"),
            ]
        );
    }

    #[test]
    fn picked_services_survive_a_save_and_can_be_forgotten() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("settings.toml");
        let mut s = Settings::default();
        s.set_service("git.example.com:8443", Some("gitlab"));
        s.save(&path).expect("save");
        let mut loaded = Settings::load(&path).expect("load");
        assert_eq!(
            loaded
                .services
                .get("git.example.com:8443")
                .map(String::as_str),
            Some("gitlab")
        );
        loaded.set_service("git.example.com:8443", None);
        assert!(loaded.services.is_empty());
    }

    #[test]
    fn skipped_confirmations_are_unique() {
        let mut c = ConfirmSettings::default();
        c.skip("pull");
        c.skip("pull");
        assert!(c.is_skipped("pull"));
        assert!(!c.is_skipped("push"));
        assert_eq!(c.skip.len(), 1);
    }
}
