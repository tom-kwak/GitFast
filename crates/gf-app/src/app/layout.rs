//! Composes the app window and handles its panel dividers.

use crate::theme::space;
use std::convert::identity;

use iced::widget::{center, column, container, opaque, row, stack};
use iced::{Background, Element, Length, Padding};

use super::focus::{self, Modal};
use super::{App, Message, Shortcut};
use crate::app_state::Layout;
use crate::feature::{Cx, Feature};
use crate::features::{
    agent_guide, diff_view, menu_bar, repo_picker, status_line, tab_switcher, tabs, terminal,
    toolbar, welcome, worktrees,
};
use crate::nav::Pane;
use crate::repo_tab::{OpenedTab, RepoTab};
use crate::theme::{Tokens, style};
use crate::widgets;
use crate::widgets::reorder::Reorder;
use crate::widgets::splitter::Splitter;

/// Which divider in the window is being resized.
#[derive(Debug, Clone, Copy)]
pub enum Divider {
    Files,
    Refs,
    History,
    Terminal,
}

/// The splitter widget reports a complete gesture, including double-click reset.
#[derive(Debug, Clone, Copy)]
pub enum Resize {
    Start,
    /// Distance from the start, in pixels or as a share of the history split.
    Moved(f32),
    Done,
    Reset,
}

impl Divider {
    fn widget(self, t: &Tokens, delta: impl Fn(f32) -> f32 + 'static) -> Splitter<Message> {
        let splitter = Splitter::new(
            move |distance| Message::Resize(self, Resize::Moved(delta(distance))),
            t.divider(),
            t.accent(),
        )
        .on_press(Message::Resize(self, Resize::Start))
        .on_release(Message::Resize(self, Resize::Done))
        .on_reset(Message::Resize(self, Resize::Reset));
        match self {
            Self::History | Self::Terminal => splitter.horizontal(),
            Self::Files | Self::Refs => splitter,
        }
    }
}

/// Drag origins stay fixed while the cursor moves, including past a resize limit.
#[derive(Debug)]
pub(super) struct Splitters {
    files: Option<f32>,
    refs: Option<f32>,
    history: Option<f32>,
    terminal: Option<f32>,
    window_height: f32,
    window_width: f32,
}

impl Default for Splitters {
    fn default() -> Self {
        Self {
            files: None,
            refs: None,
            history: None,
            terminal: None,
            window_height: crate::platform::INITIAL_WINDOW_HEIGHT,
            window_width: crate::platform::INITIAL_WINDOW_WIDTH,
        }
    }
}

impl Splitters {
    /// A divider is held.
    pub(super) fn dragging(&self) -> bool {
        [self.files, self.refs, self.history, self.terminal]
            .iter()
            .any(Option::is_some)
    }

    /// Keeps the terminal's upper limit (and what fits in the status
    /// line) tied to the actual window size.
    pub(super) fn set_window_size(&mut self, size: iced::Size) {
        self.window_height = size.height;
        self.window_width = size.width;
    }

    // Leave a readable code column. The saved widths are preferences:
    // shrinking a window never overwrites them.
    fn column_limits(&self, col_px: f32, refs: bool) -> (f32, f32) {
        let room = (self.window_width - 24.0) / col_px;
        let lists = room - (room * 0.50).min(64.0);
        let sidebar = (lists * 0.5).clamp(MIN_REFS_COLS, MAX_REFS_COLS);
        let files = if refs { lists - sidebar } else { lists - 4.0 };
        (sidebar, files.clamp(MIN_LIST_COLS, MAX_LIST_COLS))
    }

    fn terminal_height(&self, units: f32, font_size: f32) -> f32 {
        // Keep the header and a few shell lines visible, and leave room above for git.
        (units * font_size)
            .max(6.0 * font_size)
            .min(self.window_height * 0.7)
    }

    fn resize_terminal(&mut self, height: &mut f32, font_size: f32, event: Resize) {
        match event {
            Resize::Start => self.terminal = Some(self.terminal_height(*height, font_size)),
            Resize::Moved(dy) => {
                if let Some(start) = self.terminal {
                    *height = self.terminal_height((start - dy) / font_size, font_size) / font_size;
                }
            }
            Resize::Done => self.terminal = None,
            Resize::Reset => {
                self.terminal = None;
                *height = Layout::default().terminal_height;
            }
        }
    }
}

const MIN_LIST_COLS: f32 = 18.0;
const MAX_LIST_COLS: f32 = 120.0;
const MIN_REFS_COLS: f32 = 26.0;
const MAX_REFS_COLS: f32 = 80.0;
/// Keep both the commit list and the selected commit's changes visible.
const MIN_HISTORY_SHARE: f32 = 0.1;
const MAX_HISTORY_SHARE: f32 = 0.9;

fn resized_cols(start: f32, dx: f32, col_px: f32, min: f32, max: f32) -> f32 {
    (start + dx / col_px).clamp(min, max)
}

fn resized_share(start: f32, dy: f32) -> f32 {
    (start + dy).clamp(MIN_HISTORY_SHARE, MAX_HISTORY_SHARE)
}

fn resize_split(
    origin: &mut Option<f32>,
    size: &mut f32,
    default: f32,
    event: Resize,
    resize: impl FnOnce(f32, f32) -> f32,
) {
    match event {
        Resize::Start => *origin = Some(*size),
        Resize::Moved(delta) => *size = resize(*origin.get_or_insert(*size), delta),
        Resize::Done => *origin = None,
        Resize::Reset => *size = default,
    }
}

impl App {
    /// Updates the preview during a drag; the final size is stored on release or reset.
    pub(super) fn resize_divider(&mut self, divider: Divider, event: Resize) {
        let layout = &mut self.state.layout;
        let col_px = self.tokens.cols(1);
        let (refs_limit, files_limit) = self.splitters.column_limits(col_px, layout.show_refs);
        match divider {
            Divider::Files => resize_split(
                &mut self.splitters.files,
                &mut layout.list_cols,
                crate::app_state::DEFAULT_LIST_COLS,
                event,
                |start, dx| {
                    resized_cols(
                        start.min(files_limit),
                        dx,
                        col_px,
                        MIN_LIST_COLS,
                        files_limit,
                    )
                },
            ),
            Divider::Refs => resize_split(
                &mut self.splitters.refs,
                &mut layout.refs_cols,
                crate::app_state::DEFAULT_REFS_COLS,
                event,
                |start, dx| {
                    resized_cols(start.min(refs_limit), dx, col_px, MIN_REFS_COLS, refs_limit)
                },
            ),
            Divider::History => resize_split(
                &mut self.splitters.history,
                &mut layout.history_share,
                crate::app_state::DEFAULT_HISTORY_SHARE,
                event,
                resized_share,
            ),
            Divider::Terminal => self.splitters.resize_terminal(
                &mut layout.terminal_height,
                self.tokens.font_size,
                event,
            ),
        }
    }

    fn terminal_panel<'a>(&'a self, tab: &'a RepoTab) -> Element<'a, Message> {
        let t = &self.tokens;
        let interactive = self.terminal_accepts_input();
        let focused = self.terminal_has_focus();
        let shell: Element<'_, Message> = if let Some(view) = tab.terminal.view(
            interactive,
            focused,
            t,
            Message::Terminal,
            Message::Terminals,
        ) {
            view
        } else {
            // No shell: the last one could not start.
            let status = tab.terminal.status.as_deref().unwrap_or("No shell");
            row![
                widgets::dim(t, status),
                widgets::text_button(
                    t,
                    "Retry",
                    None,
                    Some(Message::Terminals(terminal::Message::New))
                )
            ]
            .spacing(space::M)
            .into()
        };
        let narrow = self.state.layout.terminal_list_narrow;
        let body = match tab.terminal.list(t, narrow) {
            Some(list) => row![shell, list.map(Message::Terminals)].spacing(terminal::LIST_GAP),
            None => row![shell],
        };
        let actions = tab.terminal.actions(t, narrow).map(Message::Terminals);
        let panel = focus::focus_border(
            t,
            focused,
            widgets::panel_with_header(t, terminal_title(t, &tab.terminal), actions, body),
        );
        // The outer window clears shell focus first, so presses inside retake it.
        widgets::press::on_press_first(panel, Some(Message::TerminalFocus(true)))
    }

    /// Keeps the window's widget tree and overlay layers stable across updates.
    pub fn view(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let tab = self.active_tab();
        let cx = Cx {
            tokens: t,
            snapshot: tab.and_then(|tab| tab.snapshot.as_deref()),
            conflicts: tab.map_or(&[], |tab| &tab.conflict_files),
            all_branches: tab.is_some_and(|t| t.all_branches),
            file_tree: false,
            staging: tab.is_some_and(|tab| tab.stage_update.is_some()),
        };
        let spinner = widgets::spinner_frame(self.tick);
        let checkout = tab.and_then(|tab| self.checkouts.get(&tab.repo.handle().git_dir));
        let checkout_indicator = checkout.map(|c| (c.target.as_str(), spinner));

        let body: Element<'_, Message> = match tab {
            None => welcome::view(
                t,
                &self.state.recent,
                &self.missing_recent_folders,
                self.welcome_recent_scroll,
                self.drop_hover,
                self.git_missing,
            )
            .map(Message::Welcome),
            Some(tab) => {
                let layout = &self.state.layout;
                let active = self.framed_pane();
                let (refs_limit, files_limit) = self
                    .splitters
                    .column_limits(t.char_width(), layout.show_refs);
                let left: Element<'_, Message> = if layout.show_refs {
                    let mode = self.refs_mode();
                    let list = match mode {
                        worktrees::RefsMode::Refs => tab
                            .sidebar
                            .view_with_checkout(cx, checkout_indicator)
                            .map(Message::Sidebar),
                        worktrees::RefsMode::Worktrees => {
                            tab.worktrees.view(cx).map(Message::Worktrees)
                        }
                    };
                    container(
                        column![
                            refs_mode_tabs(t, tab, mode),
                            focus::pane_frame(t, Pane::Sidebar, active, list)
                        ]
                        // Level with the main area's tabs and panel.
                        .spacing(if t.look.neutral_controls { 4 } else { 2 }),
                    )
                    .width(Length::Fixed(t.cols(1) * layout.refs_cols.min(refs_limit)))
                    .into()
                } else {
                    // One strip per tab, so either opens straight away.
                    let mode = self.refs_mode();
                    // ⌘B reopens the current tab, ⌘⇧B the worktrees.
                    let strip = |m: worktrees::RefsMode, label, hint: &str| {
                        let key = match m {
                            _ if mode == m => " ⌘B",
                            worktrees::RefsMode::Worktrees => " ⌘⇧B",
                            worktrees::RefsMode::Refs => "",
                        };
                        widgets::StripTab {
                            label,
                            hint: format!("{hint}{key}"),
                            on_press: Message::RefsMode(m),
                            current: mode == m,
                        }
                    };
                    widgets::collapsed_strips(
                        t,
                        "»",
                        vec![
                            strip(worktrees::RefsMode::Refs, "REFS", "show refs"),
                            strip(
                                worktrees::RefsMode::Worktrees,
                                "WORKTREES",
                                "show worktrees",
                            ),
                        ],
                    )
                };
                use crate::features::op_banner;
                let op = cx.snapshot.and_then(|s| {
                    op_banner::view(t, &s.state, s.conflict_count(), tab.bisect.as_ref())
                });
                // Changes gf stashed when the user left this branch.
                let left_here = cx
                    .snapshot
                    .filter(|s| s.state.is_clean())
                    .and_then(|s| s.left_here())
                    .filter(|e| !tab.left_dismissed.contains(&e.id))
                    .map(|e| op_banner::left_changes(t, e));
                let mut main = column![].spacing(space::XS);
                for banner in op.into_iter().chain(left_here) {
                    main = main.push(banner.map(Message::Banner));
                }
                let main: Element<'_, Message> = main
                    .push(main_area(
                        t,
                        tab,
                        cx,
                        active,
                        layout,
                        layout.list_cols.min(files_limit),
                        tab.terminal
                            .tab_selected()
                            .then(|| self.terminal_panel(tab)),
                    ))
                    .into();
                if layout.show_refs {
                    // The divider takes the place of the gap.
                    let divider = Divider::Refs.widget(t, identity);
                    row![left, divider, main].height(Length::Fill).into()
                } else {
                    row![left, main]
                        .spacing(space::XS)
                        .height(Length::Fill)
                        .into()
                }
            }
        };

        let mut layout = column![
            self.menus_in_window.then(|| {
                // The outer window clears shell focus first: a menu leaves
                // the keyboard with the shell.
                let titles = widgets::press::on_press_first(
                    menu_bar::view(t, None).map(Message::MenuBar),
                    self.terminal_focused
                        .then_some(Message::TerminalFocus(true)),
                );
                container(titles).width(Length::Fill).style(style::bar(t))
            }),
            tabs::view(
                t,
                &self.tabs,
                &self.projects(),
                self.active,
                self.tab_list.is_some(),
                self.tree_menu_view(t),
            )
            .map(Message::Tabs)
        ]
        .height(Length::Fill);
        if let Some(tab) = tab {
            layout = layout.push(
                toolbar::view(t, tab, self.sync.as_ref().map(|(s, _)| s), spinner)
                    .map(Message::Toolbar),
            );
        }
        let to_connect = self.agents_to_guide();
        layout = layout.push((!to_connect.is_empty()).then(|| {
            let banner = agent_guide::view(t, &to_connect, self.connecting_agents);
            container(banner.map(Message::AgentGuide)).padding(Padding {
                top: t.look.window_padding,
                right: t.look.window_padding,
                left: t.look.window_padding,
                bottom: 0.0,
            })
        }));
        layout = layout.push(
            container(body)
                .padding(t.look.window_padding)
                .height(Length::Fill),
        );
        if let Some(tab) = tab.filter(|tab| tab.terminal.in_panel()) {
            layout = layout.push(Divider::Terminal.widget(t, identity)).push(
                container(self.terminal_panel(tab))
                    .height(
                        self.splitters
                            .terminal_height(self.state.layout.terminal_height, t.font_size),
                    )
                    .padding(Padding::from([0.0, t.look.window_padding])),
            );
        } else if !tab.is_some_and(|tab| tab.terminal.tab_selected()) {
            if self.state.layout.show_command_log {
                layout = layout.push(
                    container(self.log.view(cx).map(Message::Log))
                        .padding(Padding::from([0.0, t.look.window_padding]))
                        .height(Length::Fixed(crate::features::command_log::height(t))),
                );
            }
            if self.shows_prompt() {
                layout = layout.push(
                    container(self.prompt.view(cx).map(Message::Prompt))
                        .padding(Padding::from([space::XXS, space::M])),
                );
            }
        }
        layout = layout.push(status_line::view(
            t,
            // Less the bar's own padding.
            self.splitters.window_width - 16.0,
            tab,
            // A clone has its own line (its git counts as running too).
            (self.shows_busy(checkout.is_some()) && (self.cloning.is_none() || checkout.is_some()))
                .then_some((
                    spinner,
                    checkout.map(|c| {
                        let target = &c.target;
                        target
                            .strip_prefix("refs/heads/")
                            .or_else(|| target.strip_prefix("refs/remotes/"))
                            .unwrap_or(target)
                    }),
                )),
            self.cloning.as_ref().map(|c| status_line::Running {
                text: format!("{spinner} {}", c.status()),
                on_cancel: Message::CancelClone,
            }),
            self.flash.as_ref(),
            tab.map(|tab| status_line::UndoBar {
                undo: tab.undo.next(false).map(|s| s.label.clone()),
                redo: tab.undo.next(true).map(|s| s.label.clone()),
                on_undo: Message::Undo,
                on_redo: Message::Redo,
                on_list: Message::UndoList(crate::features::undo_list::Message::Toggle),
            }),
            tab.map(|tab| status_line::Panels {
                on_log: Message::Key(Shortcut::ToggleLog),
                log_open: self.state.layout.show_command_log && !tab.terminal.visible(),
                agent: self.agent_button(),
                on_refresh: Message::Key(Shortcut::Refresh),
            }),
            self.update_button(),
            status_line::Actions {
                on_changes: tab
                    .is_some_and(|tab| tab.git_view() != Some(diff_view::Role::Local))
                    .then_some(Message::ShowChanges),
                on_flash: Message::FlashPressed,
            },
        ));

        // Pressed first, so a press in the shell panel (inside) wins.
        let base = container(widgets::press::on_press_first(
            layout,
            self.terminal_focused
                .then_some(Message::TerminalFocus(false)),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::app(t));

        let modal = self.modal();
        // Clicking the shade around the open window closes it.
        let close_on_shade = match &modal {
            Some(Modal::Picker(_)) => Some(Message::Picker(repo_picker::Message::Close)),
            Some(Modal::FindInFiles(_)) => Some(Message::FindInFiles(
                crate::features::find_in_files::Message::Close,
            )),
            _ => None,
        };
        let modal: Option<Element<'_, Message>> = match modal {
            Some(Modal::Dialog(dialog)) => Some(dialog.view(t).map(Message::Dialog)),
            Some(Modal::Code(code)) => Some(code.view(cx).map(Message::CodeDialog)),
            Some(Modal::NewSession(window)) => Some(window.view(t).map(Message::NewSession)),
            Some(Modal::Picker(picker)) => Some(picker.view(cx).map(Message::Picker)),
            Some(Modal::FindInFiles(find)) => Some(find.view(cx).map(Message::FindInFiles)),
            Some(Modal::Switcher(selected)) => Some(
                tab_switcher::view(t, &self.tabs, &self.projects(), &self.mru_order(), selected)
                    .map(Message::Switcher),
            ),
            Some(Modal::Rebase(editor)) => Some(editor.view(t).map(Message::RebaseEditor)),
            Some(Modal::Conflict(tab, conflict)) => {
                let editor = conflict.view(
                    t,
                    crate::features::conflict_view::Files {
                        left: &tab.conflict_files,
                        drafts: &tab.conflict_drafts,
                        completed: &tab.conflict_completed,
                        undoable: Self::undoable_resolution(tab),
                        steps: [false, true].map(|redo| {
                            Self::undoes_from_resolver(tab, redo) && tab.undo.next(redo).is_some()
                        }),
                    },
                    cx.snapshot,
                    Self::finish_label(tab),
                );
                Some(
                    container(editor.map(Message::Conflict))
                        .padding([space::M, space::M])
                        .into(),
                )
            }
            Some(Modal::Settings) | None => None,
        };
        // The layer structure never changes: switching the root between
        // `base` and `stack![base, …]` would rebuild the widget tree and
        // reset every scroll position (lists jumped to the top whenever a
        // menu or dialog opened). Empty layers are plain spaces.
        let empty = || -> Element<'_, Message> { iced::widget::space().into() };
        fn shaded<'a>(
            t: &Tokens,
            content: Element<'a, Message>,
            close_on_shade: Option<Message>,
        ) -> Element<'a, Message> {
            let shade = t.modal_shade();
            let backdrop = container(iced::widget::space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(shade)),
                    ..container::Style::default()
                });
            let (backdrop, content) = if let Some(close) = close_on_shade {
                // The window is marked opaque; its margins pass clicks here.
                (
                    iced::widget::mouse_area(backdrop).on_press(close).into(),
                    content,
                )
            } else {
                (Element::from(backdrop), opaque(content))
            };
            opaque(stack![backdrop, center(content)])
        }
        // Settings stays in view under a dialog it opened (log in, remove a
        // login), so the dialog keeps its context.
        let settings_layer: Element<'_, Message> = if self.settings_open {
            shaded(t, self.settings_view(t).map(Message::Settings), None)
        } else {
            empty()
        };
        let modal_layer: Element<'_, Message> = match modal {
            None => empty(),
            Some(modal) => shaded(t, modal, close_on_shade),
        };
        let undo_list = self
            .undo_list
            .as_ref()
            .zip(self.active_tab().map(|t| &t.undo));
        let menu_layer: Element<'_, Message> = match (&self.menu, &self.tab_list, undo_list) {
            // Its own layer takes presses like `opaque`, but lets a right-click
            // outside the menu through to the row it lands on.
            (Some(menu), _, _) => {
                // The titles again, over the layer that covers them.
                let titles = menu.bar().map_or_else(empty, |open| {
                    menu_bar::view(t, Some(open)).map(Message::MenuBar)
                });
                stack![menu.view(t).map(Message::Menu), titles].into()
            }
            (None, Some(list), _) => {
                let above = if self.menus_in_window {
                    menu_bar::height(t)
                } else {
                    0.0
                };
                opaque(
                    list.view(t, &self.tabs, &self.projects(), self.active, above)
                        .map(Message::TabList),
                )
            }
            (None, None, Some((list, history))) => {
                opaque(list.view(t, history).map(Message::UndoList))
            }
            (None, None, None) => empty(),
        };
        let screen: Element<'_, Message> =
            stack![base, settings_layer, modal_layer, menu_layer].into();
        self.pointer
            .track(screen, crate::features::history::search::INPUT_ID)
    }
}

/// `FillPortion`s for the commit list and the changes under it.
fn history_portions(share: f32) -> (u16, u16) {
    let top = (share.clamp(MIN_HISTORY_SHARE, MAX_HISTORY_SHARE) * 1000.0).round() as u16;
    (top, 1000 - top)
}

/// The file list beside the diff, the divider to resize it and the diff:
/// one width for HISTORY and WORKING TREE.
fn list_split<'a>(
    t: &'a Tokens,
    list_cols: f32,
    list: Element<'a, Message>,
    diff: Element<'a, Message>,
) -> Element<'a, Message> {
    let divider = Divider::Files.widget(t, identity);
    row![
        container(list).width(Length::Fixed(t.cols(1) * list_cols)),
        divider,
        container(diff).width(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// Icon of a tab above a panel, as its text: lit when current.
fn tab_icon_color(t: &Tokens, current: bool) -> iced::Color {
    if current { t.fg } else { t.dim }
}

/// `[≡ REFS] [⌂ WORKTREES 3]` above the refs panel (⌘⇧B switches).
fn refs_mode_tabs<'a>(
    t: &'a Tokens,
    tab: &'a RepoTab,
    current: worktrees::RefsMode,
) -> Element<'a, Message> {
    use worktrees::RefsMode;
    let trees = tab.worktrees.cards().len();
    let mode_tab = |mode: RefsMode, label: String, hint: &str| {
        // Above: below would cover the panel's own header buttons.
        let selected = current == mode;
        let tab = iced::widget::button(widgets::label(
            t,
            &t.title(&label),
            tab_icon_color(t, selected),
        ))
        .padding(t.pad(2.0, 8.0))
        .style(style::view_tab(t, selected))
        .on_press(Message::RefsMode(mode));
        widgets::tip_top(
            t,
            widgets::underlined(tab, t.accent(), selected),
            hint.into(),
        )
    };
    row![
        mode_tab(
            RefsMode::Refs,
            "≡ REFS".into(),
            "branches, tags, stashes ⌘⇧B"
        ),
        mode_tab(
            RefsMode::Worktrees,
            if trees > 1 {
                format!("⌂ WORKTREES {trees}")
            } else {
                "⌂ WORKTREES".into()
            },
            "every working tree at a glance ⌘⇧B",
        ),
    ]
    .spacing(space::XXS)
    .into()
}

/// Between the main area's tabs.
const TAB_GAP: f32 = 2.0;

/// Brings an opened tab of the main area to the front.
fn show_opened(tab: OpenedTab) -> Message {
    match tab {
        OpenedTab::Requests => Message::CodeView(diff_view::Role::Request),
        OpenedTab::Files => Message::ShowFiles,
        OpenedTab::Terminal => Message::ShowTerminalTab,
    }
}

/// The main area shows History, Working Tree, or the terminal moved here.
/// ⌘E switches between the two Git views:
///
/// ```text
/// [◆ HISTORY] [● WORKING TREE 3] +      [◆ HISTORY] [● WORKING TREE 3] +
/// ┌ HISTORY ─────────────────┐           ┌ WORKING TREE ─────┬ COMMIT ┐
/// ├ CHANGES (commit) ────────┤           ├ CHANGES (local) ──┴────────┤
/// └──────────────────────────┘           └────────────────────────────┘
/// ```
///
/// There is one CHANGES view; its color (blue = a commit, yellow = your
/// local work) and the active tab say which changes are shown. Each mode
/// keeps its own selection and scroll position.
/// Width of the file list column (columns of text), the same in HISTORY
/// (commit files) and WORKING TREE (changed files), so the divider to the
/// diff stays put when switching between them.
fn main_area<'a>(
    t: &'a Tokens,
    tab: &'a RepoTab,
    cx: Cx<'a>,
    active: Option<Pane>,
    layout: &Layout,
    list_cols: f32,
    terminal_panel: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let frame = move |pane: Pane, content: Element<'a, Message>| {
        focus::pane_frame(t, pane, active, content)
    };
    use diff_view::Role;
    let changed = cx.snapshot.map(|s| s.change_files.changed_count());
    let mode_tab = |message,
                    label: &str,
                    count: Option<usize>,
                    close: Option<Message>,
                    hint: &str,
                    accent,
                    selected| {
        // Takes the click itself: the tab is not shown first.
        let color = tab_icon_color(t, selected);
        let close = close.map(|message| {
            iced::widget::button(widgets::close_mark(t, color))
                .padding([0.0, space::XXS])
                .style(style::quiet_button(t, color))
                .on_press(message)
        });
        let tab = iced::widget::button(
            row![
                widgets::label(t, &t.title(label), tab_icon_color(t, selected)),
                count.map(|n| widgets::change_count(t, n, selected)),
                close,
            ]
            .spacing(t.char_width())
            .align_y(iced::Alignment::Center),
        )
        .padding(t.pad(2.0, 10.0))
        .style(style::view_tab(t, selected))
        .on_press(message);
        widgets::tip(t, widgets::underlined(tab, accent, selected), hint.into())
    };
    let working_hint = match changed {
        None => "Uncommitted changes".to_owned(),
        Some(0) => "No uncommitted changes".to_owned(),
        Some(n) => widgets::format::count(n as u64, "uncommitted change"),
    };
    let in_front = tab.git_view();
    let selected = |role| in_front == Some(role);
    let mut tabs = row![
        mode_tab(
            Message::CodeView(Role::Commit),
            "◆ HISTORY",
            None,
            None,
            if selected(Role::Local) {
                "Commit history · ⌘[ or ⌘E"
            } else {
                "Commit history · ⌘["
            },
            Role::Commit.accent(t),
            selected(Role::Commit),
        ),
        mode_tab(
            Message::CodeView(Role::Local),
            "● WORKING TREE",
            changed.filter(|&n| n > 0),
            None,
            &if terminal_panel.is_none() && !selected(Role::Local) {
                format!("{working_hint} · ⌘] or ⌘E")
            } else {
                format!("{working_hint} · ⌘]")
            },
            Role::Local.accent(t),
            selected(Role::Local),
        ),
    ];
    // The ones opened from `+`, in the order they were opened or dragged to.
    let opened = tab.opened_tabs();
    let movable = opened.len() > 1;
    let opened_tab = |tool: &OpenedTab| {
        let (label, close, hint, accent, in_front) = match tool {
            OpenedTab::Requests => {
                let link = tab.requests_tab()?;
                let what = link.terms.change;
                (
                    format!("⎇ {}S", what.to_uppercase()),
                    Message::CloseRequests,
                    format!("{what}s of {} on {} · ⌘⇧P", link.project, link.host),
                    Role::Request.accent(t),
                    selected(Role::Request),
                )
            }
            OpenedTab::Files => (
                "≡ FILES".to_owned(),
                Message::CloseFiles,
                "this working tree's files, to read and edit".to_owned(),
                t.accent(),
                tab.files_in_front(),
            ),
            OpenedTab::Terminal => (
                "▣ TERMINAL".to_owned(),
                Message::CloseTerminalTab,
                "this repository's terminals · × closes them all".to_owned(),
                t.accent(),
                terminal_panel.is_some(),
            ),
        };
        let hint = if movable {
            format!("{hint} · drag (or ⌘⌥[ ⌘⌥]) to move")
        } else {
            hint
        };
        Some(mode_tab(
            show_opened(*tool),
            &label,
            None,
            Some(close),
            &hint,
            accent,
            in_front,
        ))
    };
    let items: Vec<_> = opened.iter().filter_map(opened_tab).collect();
    if !items.is_empty() {
        let picked = opened.clone();
        // A picked-up tab is shown at once, like a repository's.
        tabs = tabs.push(
            Reorder::new(items)
                .spacing(TAB_GAP)
                .on_pick(move |i| show_opened(picked[i]))
                .on_drop(move |from, to| Message::MoveOpenedTab(opened[from], opened[to])),
        );
    }
    let tabs = tabs
        .push(widgets::icon_button(
            t,
            "+",
            t.accent(),
            "agent, requests, terminal or files ⌘N",
            Message::NewMenu,
        ))
        .spacing(TAB_GAP)
        .align_y(iced::Alignment::Center);
    if let Some(panel) = terminal_panel {
        return column![tabs, panel]
            .spacing(space::XS)
            .width(Length::Fill)
            .into();
    }
    if tab.files_in_front() {
        use crate::feature::Feature;
        let id = tab.repo.id();
        let files = move |m| Message::Files(id, m);
        let list = frame(Pane::Tree, tab.files.view(cx).map(files));
        let file = frame(Pane::File, tab.files.file_view(cx).map(files));
        return column![tabs, list_split(t, list_cols, list, file)]
            .spacing(space::XS)
            .width(Length::Fill)
            .into();
    }

    match tab.code_view {
        Role::Commit => {
            let file_tree = layout.history_file_dirs;
            // Built where the split is laid out (see below), so `Fn`.
            let changes = move || -> Element<'a, Message> {
                list_split(
                    t,
                    list_cols,
                    frame(
                        Pane::Files,
                        tab.commit_diff
                            .files_view(Cx { file_tree, ..cx })
                            .map(Message::CommitDiff),
                    ),
                    frame(
                        Pane::Diff,
                        tab.commit_diff.view(cx).map(Message::CommitDiff),
                    ),
                )
            };
            let split: Element<'a, Message> = if layout.show_history || !tab.has_history_details() {
                let (top_part, bottom_part) = history_portions(layout.history_share);
                // The drag is turned into a share of the height the two
                // split, which only the layout knows.
                iced::widget::responsive(move |size| {
                    let details = tab.has_history_details();
                    let graph = frame(
                        Pane::History,
                        tab.history
                            .view_with_details(cx, details)
                            .map(Message::History),
                    );
                    let top = container(graph).height(Length::FillPortion(top_part));
                    if !details {
                        return column![top].height(Length::Fill).into();
                    }
                    let height = size.height.max(1.0);
                    let divider = Divider::History.widget(t, move |dy| dy / height);
                    column![
                        top,
                        divider,
                        container(changes()).height(Length::FillPortion(bottom_part)),
                    ]
                    .height(Length::Fill)
                    .into()
                })
                .into()
            } else {
                column![
                    widgets::collapsed_bar(
                        t,
                        widgets::label(t, &t.title("▾ HISTORY"), t.accent()),
                        "show history ⌘⇧H",
                        Message::Key(Shortcut::ToggleHistory),
                    ),
                    container(changes()).height(Length::Fill),
                ]
                .spacing(space::XS)
                .into()
            };
            column![tabs, split]
                .spacing(space::XS)
                .width(Length::Fill)
                .into()
        }
        // WORKING TREE: changed files over the commit box on the left, the
        // selected file's changes on the right.
        Role::Local => {
            let left = column![
                container(frame(
                    Pane::Changes,
                    tab.changes
                        .view(Cx {
                            file_tree: layout.working_tree_dirs,
                            staging: tab.commit.is_committing(),
                            ..cx
                        })
                        .map(Message::Changes)
                ))
                .height(Length::FillPortion(3)),
                // Folded to its summary line, the commit box leaves the
                // space to the files.
                container(tab.commit.view(cx).map(Message::Commit)).height(
                    if tab.commit.details_open() {
                        Length::FillPortion(2)
                    } else {
                        Length::Shrink
                    }
                ),
            ]
            .spacing(space::XS);
            let diff = frame(Pane::Diff, tab.local_diff.view(cx).map(Message::LocalDiff));
            column![tabs, list_split(t, list_cols, left.into(), diff),]
                .spacing(space::XS)
                .width(Length::Fill)
                .into()
        }
        // The list on the left; the picked one on the right, its files
        // over the diff so that the diff keeps the width.
        Role::Request => {
            let list = frame(
                Pane::Requests,
                tab.requests.list_view(cx).map(Message::Requests),
            );
            let body: Element<'a, Message> = if tab.requests.in_files() {
                let files = Cx {
                    file_tree: layout.history_file_dirs,
                    ..cx
                };
                column![
                    container(frame(
                        Pane::Files,
                        tab.request_diff.files_view(files).map(Message::RequestDiff),
                    ))
                    .height(Length::FillPortion(2)),
                    container(frame(
                        Pane::Diff,
                        tab.request_diff.view_with(
                            cx,
                            Message::RequestDiff,
                            Some(Box::new(move |line| {
                                tab.requests.note(cx, line).map(Message::Requests)
                            })),
                        ),
                    ))
                    .height(Length::FillPortion(5)),
                    tab.requests
                        .lines_view(cx)
                        .map(|lines| lines.map(Message::Requests)),
                ]
                .spacing(space::XS)
                .into()
            } else {
                frame(
                    Pane::Request,
                    tab.requests.picked_body(cx).map(Message::Requests),
                )
            };
            let detail = column![
                tab.requests
                    .picked_head(cx)
                    .map(|head| head.map(Message::Requests)),
                body,
            ]
            .spacing(space::XS);
            column![tabs, list_split(t, list_cols, list, detail.into())]
                .spacing(space::XS)
                .width(Length::Fill)
                .into()
        }
    }
}

/// `─ TERMINAL · zsh · crates/gf-app`: where a lone shell is, in yellow
/// when a `git` there would not act on the tab's repository.
fn terminal_title<'a>(t: &Tokens, state: &terminal::State) -> Element<'a, Message> {
    let title = state.title();
    let plain_title = |title: &str| -> Element<'a, Message> {
        if !t.look.neutral_controls {
            return widgets::dim(t, format!("─ {title} ")).into();
        }
        // The shell's name and its agent's status are drawn as they are.
        let (word, names) = title.split_once(" · ").unwrap_or((title, ""));
        row![
            widgets::panel_title(t, word, None),
            (!names.is_empty()).then(|| widgets::mono(t, format!(" · {names} "))),
        ]
        .into()
    };
    let Some(label) = state.location() else {
        return plain_title(&title);
    };
    let place = if label.away {
        widgets::colored(t, label.text, t.warning()).size(t.small())
    } else {
        widgets::dim(t, label.text)
    };
    row![
        plain_title(&title),
        widgets::dim(t, "· "),
        place.wrapping(iced::widget::text::Wrapping::None),
        widgets::dim(t, " "),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_windows_bound_both_lists_without_changing_the_preferences() {
        let mut s = Splitters::default();
        s.set_window_size(iced::Size::new(984.0, 600.0));
        assert_eq!(s.column_limits(8.0, true), (30.0, 30.0));
        assert_eq!(s.column_limits(8.0, false), (30.0, 56.0));
        s.set_window_size(iced::Size::new(1280.0, 820.0));
        let (refs, files) = s.column_limits(8.0, true);
        assert!(
            refs > crate::app_state::DEFAULT_REFS_COLS
                && files > crate::app_state::DEFAULT_LIST_COLS
        );
        assert_eq!(s.column_limits(32.0, true), (MIN_REFS_COLS, MIN_LIST_COLS));
    }

    #[test]
    fn a_clamped_drag_keeps_its_original_width() {
        let mut origin = None;
        let mut width = 34.0;
        let resize = |start, dx| resized_cols(start, dx, 8.0, MIN_LIST_COLS, MAX_LIST_COLS);
        resize_split(&mut origin, &mut width, 34.0, Resize::Start, resize);
        resize_split(&mut origin, &mut width, 34.0, Resize::Moved(5000.0), resize);
        assert!((width - MAX_LIST_COLS).abs() < f32::EPSILON);
        resize_split(&mut origin, &mut width, 34.0, Resize::Moved(80.0), resize);
        assert!((width - 44.0).abs() < f32::EPSILON);
        resize_split(&mut origin, &mut width, 34.0, Resize::Done, resize);
        assert!(origin.is_none());
    }

    #[test]
    fn the_terminal_divider_drags_from_the_height_displayed_in_the_window() {
        let mut splitters = Splitters::default();
        splitters.set_window_size(iced::Size::new(1280.0, 300.0));
        let mut height = 40.0;
        splitters.resize_terminal(&mut height, 10.0, Resize::Start);
        splitters.resize_terminal(&mut height, 10.0, Resize::Moved(20.0));
        assert!((height - 19.0).abs() < f32::EPSILON);
    }

    #[test]
    fn dragging_the_history_divider_moves_its_share_within_limits() {
        assert!((resized_share(0.4, 0.1) - 0.5).abs() < 1e-6);
        assert!((resized_share(0.4, -5.0) - MIN_HISTORY_SHARE).abs() < f32::EPSILON);
        assert!((resized_share(0.4, 5.0) - MAX_HISTORY_SHARE).abs() < f32::EPSILON);
        assert_eq!(history_portions(0.4), (400, 600));
        // A hand-edited setting past the limits still leaves both visible.
        assert_eq!(history_portions(0.0), (100, 900));
        assert_eq!(history_portions(2.0), (900, 100));
    }

    #[test]
    fn dragging_the_divider_follows_the_cursor_within_limits() {
        // 8px columns: 80px right of the start is 10 columns wider.
        assert!(
            (resized_cols(34.0, 80.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - 44.0).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(34.0, -1000.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - MIN_LIST_COLS).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(34.0, 5000.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - MAX_LIST_COLS).abs()
                < f32::EPSILON
        );
        // Coming back from past a limit lands where the cursor is.
        assert!(
            (resized_cols(34.0, -16.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - 32.0).abs()
                < f32::EPSILON
        );
        // The refs panel has its own range.
        assert!(
            (resized_cols(36.0, 80.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - 46.0).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(36.0, -1000.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - MIN_REFS_COLS).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(36.0, 5000.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - MAX_REFS_COLS).abs()
                < f32::EPSILON
        );
    }
}
