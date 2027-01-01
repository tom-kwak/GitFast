//! UI features, one folder each. Stateful features implement
//! [`crate::feature::Feature`]; pure views (tab bar, toolbar, status line,
//! welcome) are plain functions.

pub mod agent_guide;
pub mod change_requests;
pub mod changes;
pub mod code_view;
pub mod command_log;
pub mod commit_box;
pub mod conflict_view;
pub mod context_menu;
pub mod dialog;
pub mod diff_view;
pub mod files;
pub mod find_in_files;
pub mod history;
pub mod menu_bar;
pub mod new_session;
pub mod op_banner;
pub mod prompt;
pub mod rebase_editor;
pub mod repo_picker;
pub mod settings_view;
pub mod sidebar;
pub mod status_line;
pub mod tab_list;
pub mod tab_switcher;
pub mod tabs;
pub mod terminal;
pub mod toolbar;
pub mod tree_menu;
pub mod undo_list;
pub mod welcome;
pub mod worktrees;
