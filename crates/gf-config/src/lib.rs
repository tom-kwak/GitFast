//! App settings, repository bookmarks/workspaces, keymaps and storage paths.

mod jira;
mod paths;
mod settings;

pub use gf_hosting::Account;
pub use jira::JiraSettings;
pub use paths::{APP_NAME, APP_ORGANIZATION, APP_QUALIFIER, AppPaths};
pub use settings::{
    AgentNotices, AppearanceSettings, ConfirmSettings, DEFAULT_CLONE_ROOT, DEFAULT_HISTORY_SHARE,
    DEFAULT_LIST_COLS, DEFAULT_REFS_COLS, DEFAULT_SCROLLBACK, EditorSettings, GitSettings,
    RepoSettings, SCROLLBACK_RANGE, Settings, TerminalSettings, UpdateSettings, WorktreeSettings,
    canonical_theme_name,
};
