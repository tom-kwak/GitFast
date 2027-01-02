//! User settings persisted as TOML (`settings.toml` in the config dir).
//!
//! Every field has a default and unknown keys are ignored, so files written
//! by older or newer versions of gf always load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gf_core::{GfError, IoResultExt, Result};
use gf_hosting::Account;
use serde::{Deserialize, Serialize};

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
    /// Shortcuts moved from their default key: action name (`open`,
    /// `refresh`, …) → key in mac glyphs (`⌘⇧O`). See `gf-app`'s keymap.
    pub keys: BTreeMap<String, String>,
    pub updates: UpdateSettings,
}

/// New versions of gf (Settings → General).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Ask GitHub for a newer release at start and once a week while it runs, and
    /// show it in the status line. Nothing is downloaded until asked.
    pub check: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { check: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// Theme preset name (see `gf-app` theme presets).
    pub theme: String,
    /// Base font size in points.
    pub font_size: u16,
    /// How round panels and controls are; `None` is the theme's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corners: Option<Corners>,
    /// How much room rows and controls take.
    pub density: Density,
}

/// The heights and spacing of the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

/// The shape of panels and controls, chosen apart from the colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    Rounded,
    Square,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "studio".into(),
            font_size: 13,
            corners: None,
            density: Density::Comfortable,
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

/// The shells in a repository tab's terminal panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// Lines of output each shell keeps to scroll back to. Read through
    /// [`TerminalSettings::scrollback_lines`], which keeps it in range.
    pub scrollback: usize,
    /// ⌥ (Alt) + a key sends ESC and the key (a Meta key, for readline's
    /// word keys) instead of the character the layout gives it (`∫`).
    pub option_as_meta: bool,
    /// gf's shells (zsh and bash) tell it when a command ends and how, which
    /// takes an addition to their startup. The user's files stay as they are.
    pub shell_integration: bool,
    /// The system notifies the user of an agent that needs an answer or
    /// finished a long turn while gf's window is behind others.
    pub notifications: bool,
}

/// Default scrollback of a shell, in lines.
pub const DEFAULT_SCROLLBACK: usize = 10_000;
/// The fewest and most scrollback lines a shell keeps.
pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<usize> = 100..=100_000;

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            scrollback: DEFAULT_SCROLLBACK,
            option_as_meta: false,
            shell_integration: true,
            notifications: true,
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
    /// Seconds between status reads of the other trees while the view is
    /// shown (their files are not watched).
    pub poll_secs: u64,
    /// Copy the git-ignored files a repository's `.worktreeinclude` lists
    /// (`.env` …) into each new worktree, as Claude Code, Conductor and
    /// other worktree tools do.
    pub copy_included: bool,
}

impl Default for WorktreeSettings {
    fn default() -> Self {
        Self {
            poll_secs: 5,
            copy_included: true,
        }
    }
}

impl Settings {
    /// Loads settings; a missing file yields defaults.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text)
                .map_err(|e| GfError::parse("settings", format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incomplete_jira_entry_keeps_the_rest_of_the_settings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[repos]\nclone_root = '/a'\n[jira.'/a/.git']\nsite = 'https://team.atlassian.net'\n",
        )
        .expect("write");
        let settings = Settings::load(&path).expect("load");
        assert_eq!(settings.repos.clone_root, Some(PathBuf::from("/a")));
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
    fn round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cfg/settings.toml");
        let mut s = Settings::default();
        s.appearance.font_size = 15;
        s.git.executable = Some("/opt/git/bin/git".into());
        s.repos.clone_root = Some("/clones".into());
        s.editor.app = "Cursor".into();
        s.editor.path = Some("/Volumes/Tools/Cursor.app".into());
        s.worktrees.copy_included = false;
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
        assert_eq!(s.appearance.theme, "studio");
        assert_eq!(s.repos.clone_root, None);
        // The folder for new worktrees is no longer a setting.
        assert_eq!(s.worktrees.poll_secs, 9);
        // Files from before the setting existed copy included files.
        assert!(s.worktrees.copy_included);
        assert_eq!(s.terminal.scrollback, DEFAULT_SCROLLBACK);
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
    fn a_saved_file_holds_only_what_the_user_picks() {
        let saved = toml::to_string(&Settings::default()).expect("serialize");
        for gone in [
            "show_",
            "_cols",
            "terminal_",
            "recent",
            "open =",
            "active",
            "last_check",
            "agents_seen",
            "agent_guide",
            "project_accounts",
            "order",
        ] {
            assert!(!saved.contains(gone), "{gone}: {saved}");
        }
    }

    #[test]
    fn invalid_file_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "appearance = 3").expect("write");
        assert!(Settings::load(&path).is_err());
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
