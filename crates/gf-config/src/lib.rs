//! App settings, repository bookmarks/workspaces, keymaps and storage paths.

mod jira;
mod paths;
mod settings;

pub use gf_hosting::Account;
pub use jira::JiraSettings;
pub use paths::{APP_NAME, APP_ORGANIZATION, APP_QUALIFIER, AppPaths};
pub use settings::{
    AppearanceSettings, ConfirmSettings, Corners, DEFAULT_CLONE_ROOT, DEFAULT_SCROLLBACK, Density,
    EditorSettings, GitSettings, RepoSettings, SCROLLBACK_RANGE, Settings, TerminalSettings,
    UpdateSettings, WorktreeSettings,
};
