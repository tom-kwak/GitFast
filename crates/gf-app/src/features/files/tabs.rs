//! The files kept open on the right of the Files tab, and their strip.

use crate::theme::space;
use std::path::Path;

use gf_git::FileVersion;
use iced::widget::{button, container, mouse_area, operation, row, scrollable, text::Wrapping};
use iced::{Element, Length, Task};

use super::{Message, State};
use crate::features::code_view;
use crate::theme::{Tokens, style};
use crate::widgets::reorder::Reorder;
use crate::widgets::{self, colored, format};

/// Id of the strip's scrollable.
const STRIP_ID: &str = "gf-file-tabs";

/// How many files keep their text; older ones without edits are read again
/// when shown.
const LOADED: usize = 10;

#[derive(Debug)]
pub(super) struct FileTab {
    viewer: code_view::State,
    /// When it was shown last.
    used: u64,
}

impl State {
    /// The open files, left to right.
    #[cfg(test)]
    pub fn paths(&self) -> Vec<&Path> {
        self.tabs.iter().map(|tab| tab.viewer.path()).collect()
    }

    /// The file on screen.
    pub fn viewer(&self) -> Option<&code_view::State> {
        self.tabs.get(self.active).map(|tab| &tab.viewer)
    }

    pub fn viewer_mut(&mut self) -> Option<&mut code_view::State> {
        self.tabs.get_mut(self.active).map(|tab| &mut tab.viewer)
    }

    pub fn viewer_of(&self, request: u64) -> Option<&code_view::State> {
        self.index_of(request).map(|i| &self.tabs[i].viewer)
    }

    pub fn viewer_of_mut(&mut self, request: u64) -> Option<&mut code_view::State> {
        self.index_of(request).map(|i| &mut self.tabs[i].viewer)
    }

    fn index_of(&self, request: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.viewer.request() == request)
    }

    /// The tab with `path` at `version` (`None`: the file as it is now).
    pub fn find_tab(&self, path: &Path, version: Option<&FileVersion>) -> Option<u64> {
        let is = |v: &code_view::State| {
            v.path() == path
                && v.other_version == version.is_some()
                && version.is_none_or(|version| v.version() == version)
        };
        let tab = self.tabs.iter().find(|tab| is(&tab.viewer))?;
        Some(tab.viewer.request())
    }

    /// Puts a tab on screen.
    pub fn activate(&mut self, request: u64) {
        let Some(at) = self.index_of(request) else {
            return;
        };
        if at != self.active
            && let Some(viewer) = self.viewer_mut()
        {
            viewer.cancel_click();
        }
        self.clock += 1;
        self.tabs[at].used = self.clock;
        self.active = at;
        self.folder = None;
        self.selected = Some(self.tabs[at].viewer.path().to_path_buf());
        self.stale = false;
        self.unload_old();
    }

    fn unload_old(&mut self) {
        let mut used: Vec<u64> = self.tabs.iter().map(|t| t.used).collect();
        used.sort_unstable_by(|a, b| b.cmp(a));
        let Some(&oldest) = used.get(LOADED - 1) else {
            return;
        };
        for tab in self.tabs.iter_mut().filter(|t| t.used < oldest) {
            tab.viewer.unload();
        }
    }

    /// A new tab, put on screen. `preview`: one to look at, which the next
    /// preview replaces; else it is kept, before the preview.
    pub fn add(&mut self, viewer: code_view::State, preview: bool) {
        let request = viewer.request();
        if preview && let Some(old) = self.preview.take() {
            // Edited ones are kept: editing pins, so this is only a guard.
            if !self.viewer_of(old).is_some_and(code_view::State::unsaved) {
                self.remove(old);
            }
        }
        let end = self.preview.and_then(|p| self.index_of(p));
        let at = end.unwrap_or(self.tabs.len());
        self.tabs.insert(at, FileTab { viewer, used: 0 });
        // The one on screen moved along.
        if at <= self.active && self.tabs.len() > 1 {
            self.active += 1;
        }
        if preview {
            self.preview = Some(request);
        }
        self.activate(request);
    }

    /// `viewer` in place of the tab `old`, put on screen.
    pub fn replace(&mut self, old: u64, viewer: code_view::State) {
        let Some(at) = self.index_of(old) else {
            return;
        };
        let request = viewer.request();
        if self.preview == Some(old) {
            self.preview = Some(request);
        }
        self.tabs[at].viewer = viewer;
        self.activate(request);
    }

    /// The preview is kept from now on.
    pub fn pin(&mut self, request: u64) {
        if self.preview == Some(request) {
            self.preview = None;
        }
    }

    /// Takes a tab away. The one on screen gives way to the one on its
    /// right, else its left: returns that, which has to be shown.
    pub fn remove(&mut self, request: u64) -> Option<u64> {
        let at = self.index_of(request)?;
        let shown = at == self.active;
        self.tabs.remove(at);
        if self.preview == Some(request) {
            self.preview = None;
        }
        if at < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        if !shown {
            return None;
        }
        let next = self.viewer().map(code_view::State::request);
        if next.is_none() {
            self.selected = None;
        }
        next
    }

    /// The tab left or right of the shown one, around the ends.
    pub fn neighbor(&self, back: bool) -> Option<u64> {
        let n = self.tabs.len();
        let by = if back { n.checked_sub(1)? } else { 1 };
        let at = (self.active + by).checked_rem(n)?;
        let request = self.tabs.get(at)?.viewer.request();
        (at != self.active).then_some(request)
    }

    /// The tabs whose edits closing the Files tab would lose.
    pub fn unsaved_tabs(&self) -> Vec<u64> {
        self.tabs
            .iter()
            .filter(|tab| tab.viewer.unsaved())
            .map(|tab| tab.viewer.request())
            .collect()
    }

    pub fn unsaved_files(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|tab| tab.viewer.unsaved())
            .map(|tab| format::repo_path(tab.viewer.path()))
            .collect()
    }

    pub(super) fn unsaved(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.viewer.unsaved() && tab.viewer.path() == path)
    }

    pub(super) fn strip<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let name = |path: &Path| {
            path.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        };
        let names: Vec<String> = self.tabs.iter().map(|t| name(t.viewer.path())).collect();
        let tabs = self.tabs.iter().enumerate().map(|(i, tab)| {
            let viewer = &tab.viewer;
            let request = viewer.request();
            let mut label = names[i].clone();
            let twice = names.iter().filter(|n| **n == label).count() > 1;
            let folder = viewer.path().parent().filter(|_| twice);
            if let Some(folder) = folder.and_then(Path::file_name) {
                label = format!("{label} — {}", folder.to_string_lossy());
            }
            if viewer.other_version {
                label.push_str(" (old)");
            }
            let shown = i == self.active;
            // The lit tab of some looks is filled with the accent.
            let lit = shown && !t.look.neutral_controls && !t.look.soft_tabs;
            let ink = if lit { t.bg } else { t.fg };
            // The preview looks unsettled: slanted, and dim when behind.
            let text = if self.preview == Some(request) {
                let italic = iced::Font {
                    style: iced::font::Style::Italic,
                    ..widgets::text_font(t)
                };
                let text = colored(t, label, if shown { ink } else { t.dim });
                text.font(italic)
            } else {
                colored(t, label, ink)
            };
            let mark = viewer.unsaved().then(|| {
                let color = if lit { ink } else { t.warning() };
                colored(t, "●", color).wrapping(Wrapping::None)
            });
            let close = button(widgets::close_mark(t, ink))
                .padding([0.0, space::XXS])
                .style(style::quiet_button(t, ink))
                .on_press(Message::Close(request));
            let line = row![text.wrapping(Wrapping::None), mark, close]
                .spacing(t.char_width())
                .align_y(iced::Alignment::Center);
            let select = button(line)
                .padding(t.pad(2.0, 10.0))
                .style(style::segment_button(t, t.accent(), shown))
                .on_press(Message::Show(request));
            let tab = mouse_area(select).on_middle_press(Message::Close(request));
            widgets::tip(t, tab, format::repo_path(viewer.path()))
        });
        let ids: Vec<u64> = self.tabs.iter().map(|t| t.viewer.request()).collect();
        let picked = ids.clone();
        // A picked-up tab is shown at once, like a repository's.
        let bar = Reorder::new(tabs.collect())
            .spacing(space::XS)
            .on_pick(move |i| Message::Show(picked[i]))
            .on_drop(move |from, to| Message::Move(ids[from], ids[to]));
        let strip = scrollable(bar)
            .id(STRIP_ID)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(2).scroller_width(2),
            ))
            .width(Length::Fill);
        container(strip).padding([t.gap(2.0), t.gap(4.0)]).into()
    }

    /// Moves the tab `from` to where `to` is. A moved preview is kept.
    pub fn move_tab(&mut self, from: u64, to: u64) {
        let (Some(a), Some(b)) = (self.index_of(from), self.index_of(to)) else {
            return;
        };
        let shown = self.viewer().map(code_view::State::request);
        let tab = self.tabs.remove(a);
        self.tabs.insert(b, tab);
        if let Some(at) = shown.and_then(|shown| self.index_of(shown)) {
            self.active = at;
        }
        self.pin(from);
    }

    /// Scrolls the strip so the tab on screen is in view.
    pub fn reveal_tab<T: Send + 'static>(&self) -> Task<T> {
        if self.tabs.len() < 2 {
            return Task::none();
        }
        #[allow(clippy::cast_precision_loss)]
        let x = self.active as f32 / (self.tabs.len() - 1) as f32;
        operation::snap_to(
            STRIP_ID,
            scrollable::RelativeOffset {
                x: Some(x),
                y: None,
            },
        )
    }
}
