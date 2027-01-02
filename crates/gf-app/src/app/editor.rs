//! The external editor, as GitHub Desktop has it: gf finds the editors
//! installed at startup, the user picks one from the dropdown in Settings
//! → Editor (or types a command), and ⌘⇧A, the file menus and the
//! worktrees view open the repository, a file or a tree in it. A failure
//! opens that dropdown, with the reason under it.

use std::path::PathBuf;

use iced::Task;

use super::dialogs::Purpose;
use super::settings::Tool;
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{self, Entry, Menu};
use crate::features::dialog::Dialog;
use crate::features::settings_view::{self, EditorOption, EditorPick, EditorRow};
use crate::platform::editors::{self, Editor, Found};

impl App {
    /// Looks for installed editors off the UI thread.
    pub(super) fn detect_editors() -> Task<Message> {
        Task::perform(
            async {
                tokio::task::spawn_blocking(editors::detect)
                    .await
                    .unwrap_or_default()
            },
            Message::EditorsFound,
        )
    }

    pub(super) fn editors_found(&mut self, found: Vec<Found>) -> Task<Message> {
        tracing::debug!(?found, "editors found");
        self.editors = Some(found);
        Task::none()
    }

    /// The editor things open in; `None` with none chosen and none found.
    pub(super) fn editor(&self) -> Option<Editor> {
        editors::resolve(
            &self.settings.editor.app,
            self.editors.as_deref().unwrap_or_default(),
            self.settings.editor.path.as_deref(),
        )
    }

    /// The chosen editor's name when it is one gf knows (found or not),
    /// with where it is now (`None`: not found and no path given).
    fn chosen_app(&self) -> Option<(String, Option<std::path::PathBuf>)> {
        match self.editor()? {
            Editor::App(f) => Some((f.name, Some(f.path))),
            // As picked from the list (`Cursor`), not a command (`cursor`).
            Editor::Command(cmd) => editors::known_name(&cmd)
                .filter(|name| *name == cmd)
                .map(|name| (name.to_owned(), None)),
        }
    }

    /// What the settings screen says about the editor.
    pub(super) fn editor_summary(&self) -> String {
        match (self.editor(), self.settings.editor.app.trim().is_empty()) {
            (Some(editor), true) => format!("editor: {} (found installed)", editor.label()),
            (Some(Editor::App(found)), false) => format!("editor: {}", found.name),
            (Some(Editor::Command(cmd)), false) => format!("editor: runs `{cmd}`"),
            (None, _) if self.editors.is_none() => "editor: looking for installed editors…".into(),
            (None, _) => "editor: none found — choose one or type a command".into(),
        }
    }

    /// ⌘⇧A: the active repository (its working tree) in the editor.
    pub(super) fn open_repo_in_editor(&mut self) -> Task<Message> {
        match self.active_tab().map(|tab| tab.repo.cwd().to_path_buf()) {
            Some(dir) => self.open_in_editor(dir),
            None => {
                self.flash(
                    NoteKind::Info,
                    "open a repository to open it in your editor",
                );
                Task::none()
            }
        }
    }

    /// Opens `path` (a folder or a file) in the editor; the editor showing
    /// up is the feedback, only failures speak.
    pub(super) fn open_in_editor(&mut self, path: PathBuf) -> Task<Message> {
        let Some(editor) = self.editor() else {
            let error = if self.editors.is_none() {
                "gf is still looking for installed editors — try again in a moment"
            } else {
                "no editor found installed — choose one or type its command"
            };
            return self.show_editor_setting(Some(error.into()));
        };
        Task::perform(
            async move {
                let label = editor.label();
                let result = tokio::task::spawn_blocking(move || editors::open(&editor, &path))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                (label, result)
            },
            |(label, result)| Message::EditorOpened(label, result),
        )
    }

    pub(super) fn editor_opened(
        &mut self,
        label: String,
        result: Result<(), String>,
    ) -> Task<Message> {
        match result {
            Ok(()) => Task::none(),
            Err(e) => {
                self.log.note(
                    NoteKind::Error,
                    format!("could not open in {label}"),
                    vec![e.clone()],
                );
                self.show_editor_setting(Some(format!("could not open in {label}: {e}")))
            }
        }
    }

    /// Puts the editor's name in menus' "open in editor" items.
    pub(super) fn name_editor_items(&self, mut menu: Menu<Message>) -> Menu<Message> {
        let Some(label) = self.editor().map(|e| e.label()) else {
            return menu;
        };
        for entry in &mut menu.entries {
            if let Entry::Item { label: item, .. } = entry
                && item == context_menu::OPEN_IN_EDITOR
            {
                *item = format!("open in {label}");
            }
        }
        menu
    }

    /// Settings → Editor with the editor list dropped down, saying why
    /// (GitHub Desktop sends a failed launch to its settings too).
    pub(super) fn show_editor_setting(&mut self, error: Option<String>) -> Task<Message> {
        let open = if self.settings_open {
            Task::none()
        } else {
            self.toggle_settings()
        };
        if !self.settings_open {
            // Something modal is up (a dialog, a menu): say it there.
            if let Some(error) = error {
                self.flash(NoteKind::Error, error);
            }
            return open;
        }
        let section = self.show_settings_section(settings_view::Section::Editor);
        self.settings_page.editor_open = true;
        self.settings_page.editor_error = error;
        Task::batch([open, section, Self::detect_editors()])
    }

    /// TOOLS → editor: what it shows and what its dropdown offers.
    pub(super) fn editor_row(&self) -> EditorRow {
        let found = self.editors.as_deref().unwrap_or_default();
        let choice = self.settings.editor.app.trim();
        let current = self.editor();
        let keys = "opens with ⌘⇧A";
        let (shown, note) = match &current {
            Some(Editor::App(f)) if choice.is_empty() => {
                (f.name.clone(), format!("picked automatically · {keys}"))
            }
            // Where it is only when the user put it there.
            Some(Editor::App(f)) if self.settings.editor.path.is_some() => (
                f.name.clone(),
                format!("at {} · {keys}", crate::widgets::format::tilde(&f.path)),
            ),
            Some(Editor::App(f)) => (f.name.clone(), keys.to_owned()),
            Some(Editor::Command(cmd)) if editors::known_name(cmd) == Some(cmd.as_str()) => (
                cmd.clone(),
                "not found here — change location… in the list".to_owned(),
            ),
            Some(Editor::Command(cmd)) => {
                let shown = if cmd.contains(editors::TARGET_PATH) {
                    cmd.clone()
                } else {
                    format!("{cmd} <path>")
                };
                (cmd.clone(), format!("runs `{shown}` · {keys}"))
            }
            None if self.editors.is_none() => ("…".into(), "looking for installed editors".into()),
            None => (
                "none found".into(),
                "choose custom command… in the list".into(),
            ),
        };
        let auto_hint = found.first().map_or_else(
            || "none found".to_owned(),
            |f| format!("first found: {}", f.name),
        );
        let mut options = vec![EditorOption {
            label: "automatic".into(),
            hint: auto_hint,
            pick: EditorPick::Auto,
            current: choice.is_empty(),
        }];
        options.extend(found.iter().map(|f| EditorOption {
            label: f.name.clone(),
            hint: crate::widgets::format::tilde(&f.path),
            pick: EditorPick::Named(f.name.clone()),
            current: !choice.is_empty() && f.name.eq_ignore_ascii_case(choice),
        }));
        // A known editor no longer found is not a command: nothing is marked.
        let custom = matches!(current, Some(Editor::Command(_)))
            && !choice.is_empty()
            && editors::known_name(choice) != Some(choice);
        if let Some((name, at)) = self.chosen_app() {
            options.push(EditorOption {
                label: "change location…".into(),
                hint: at.map_or_else(
                    || format!("{name} not found"),
                    |at| crate::widgets::format::tilde(&at),
                ),
                pick: EditorPick::Location,
                current: false,
            });
        }
        options.push(EditorOption {
            label: "custom command…".into(),
            hint: format!("the path replaces {}", editors::TARGET_PATH),
            pick: EditorPick::Custom,
            current: custom,
        });
        EditorRow {
            shown,
            note,
            options,
        }
    }

    pub(super) fn on_editor_setting(&mut self, m: settings_view::Message) -> Task<Message> {
        use settings_view::Message as M;
        let page = &mut self.settings_page;
        match m {
            M::ToggleEditors => {
                page.editor_open = !page.editor_open;
                // Looked for again: an editor may have been installed since.
                if page.editor_open {
                    return Self::detect_editors();
                }
                Task::none()
            }
            M::CloseEditors => {
                page.editor_open = false;
                Task::none()
            }
            M::PickEditor(pick) => {
                page.editor_open = false;
                page.editor_error = None;
                let app = match pick {
                    EditorPick::Auto => String::new(),
                    EditorPick::Named(name) => name,
                    EditorPick::Custom => return self.editor_command_dialog(None, None),
                    EditorPick::Location => return self.editor_path_dialog(None, None),
                };
                // A path given belongs to the editor it was given for.
                if !app.eq_ignore_ascii_case(self.settings.editor.app.trim()) {
                    self.settings.editor.path = None;
                }
                self.settings.editor.app = app;
                self.save_settings();
                let text = self.editor_summary();
                self.flash(NoteKind::Info, text);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Where the chosen editor is: the path the user gave, or where gf
    /// found it (as the placeholder: empty goes back to it).
    pub(super) fn editor_path_dialog(
        &mut self,
        typed: Option<String>,
        error: Option<String>,
    ) -> Task<Message> {
        let Some((name, _)) = self.chosen_app() else {
            return Task::none();
        };
        let found = self
            .editors
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|f| f.name == name)
            .map(|f| crate::widgets::format::tilde(&f.path));
        let given = self
            .settings
            .editor
            .path
            .as_deref()
            .map(crate::widgets::format::tilde)
            .unwrap_or_default();
        let body = vec![
            format!("Where {name} is installed, if gf found the wrong one."),
            match &found {
                Some(_) => "Leave it empty to use the one gf found.".to_owned(),
                None => "gf could not find it. Enter where it is.".to_owned(),
            },
        ];
        let example = editors::path_example(&name);
        let mut dialog = Dialog::confirm(
            format!("{name} location"),
            body,
            "Save",
            Purpose::SetTool(Tool::EditorPath),
        )
        .field("path", typed.unwrap_or(given), found.unwrap_or(example));
        dialog.error = error;
        self.open_dialog(dialog)
    }

    /// Saves the path typed in [`Self::editor_path_dialog`] once it is
    /// there; asks again otherwise.
    pub(super) fn set_editor_path(&mut self, value: &str) -> Task<Message> {
        let Some((name, _)) = self.chosen_app() else {
            return Task::none();
        };
        if value.is_empty() {
            self.settings.editor.path = None;
        } else {
            let path = crate::widgets::format::expand_tilde(value);
            if !path.exists() {
                let shown = crate::widgets::format::tilde(&path);
                return self.editor_path_dialog(
                    Some(value.to_owned()),
                    Some(format!("nothing at {shown}")),
                );
            }
            self.settings.editor.path = Some(path);
            // Automatic follows what is found; a path pins the editor.
            self.settings.editor.app = name.clone();
        }
        self.settings_page.editor_error = None;
        self.save_settings();
        let shown = self
            .editor()
            .and_then(|e| match e {
                Editor::App(f) => Some(crate::widgets::format::tilde(&f.path)),
                Editor::Command(_) => None,
            })
            .unwrap_or_default();
        self.flash(NoteKind::Info, format!("{name}: {shown}"));
        Task::none()
    }

    /// "custom command…": the command line, the current one if any.
    pub(super) fn editor_command_dialog(
        &mut self,
        typed: Option<String>,
        error: Option<String>,
    ) -> Task<Message> {
        let current = match self.editor() {
            Some(Editor::Command(cmd)) if !self.settings.editor.app.trim().is_empty() => cmd,
            _ => String::new(),
        };
        let mut dialog = Dialog::confirm(
            "Editor command",
            vec![format!(
                "The command that opens your editor. {} is replaced by what to open; without it, that goes at the end.",
                editors::TARGET_PATH
            )],
            "Save",
            Purpose::SetTool(Tool::Editor),
        )
        .field(
            "command",
            typed.unwrap_or(current),
            "code -n, subl %TARGET_PATH%",
        );
        dialog.error = error;
        self.open_dialog(dialog)
    }
}
