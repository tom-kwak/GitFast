//! Empty state shown when no repository is open: how to open one, recent
//! repositories, and the most useful shortcuts (docs/DEVELOPMENT.md §4-3).

mod logo;

use crate::theme::space;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use iced::widget::{column, container, responsive, row, rule, scrollable, text::Wrapping};
use iced::{Alignment, Element, Length, Padding};

use crate::theme::{Tokens, style};
use crate::widgets::virtual_list::{ScrollPos, virtual_column};
use crate::widgets::{self, colored, dim, format, mono};

pub const GITHUB_URL: &str = "https://github.com/tom-kwak/GitFast";
pub const SUPPORT_EMAIL: &str = "kwakjihoon0914@gmail.com";

#[derive(Debug, Clone)]
pub enum Message {
    OpenRecent(PathBuf),
    ForgetRecent(PathBuf),
    ScrollRecent(ScrollPos),
    /// The open-repository window.
    Open,
    /// The clone dialog, ready for a URL.
    Clone,
    /// Opens the project's GitHub repository.
    OpenGitHub,
    /// Opens a draft addressed to the project's support inbox.
    EmailSupport,
    /// Opens the git download page (git was not found).
    GetGit,
}

/// What to do when git does not start: gf runs every command through it.
fn git_missing_banner<'a>(t: &'a Tokens) -> Element<'a, Message> {
    let git = gf_core::git_program().display().to_string();
    column![
        colored(t, format!("✗ git not found ({git})"), t.error()),
        row![
            widgets::text_button(t, "Download Git", None, Some(Message::GetGit)),
            dim(
                t,
                "then restart gf — or give git's full path in Settings (⌘,) → Git"
            ),
        ]
        .spacing(space::L)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(space::XS)
    .into()
}

/// The support address: a quiet button, written as it is.
fn support_button<'a>(t: &'a Tokens) -> Element<'a, Message> {
    iced::widget::button(mono(t, SUPPORT_EMAIL))
        .padding(t.look.button_padding)
        .style(style::quiet_button(t, t.accent()))
        .on_press(Message::EmailSupport)
        .into()
}

fn recent_row<'a>(
    t: &'a Tokens,
    path: &Path,
    index: usize,
    missing: bool,
    last: bool,
) -> Element<'a, Message> {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let shown_path = format::tilde(path);
    let mut heading = row![].spacing(space::M).align_y(Alignment::Center);
    if missing {
        heading = heading.push(widgets::status_tag(t, "Missing".into(), None, t.warning()));
    }
    let heading = heading.push(
        colored(
            t,
            name.into_owned(),
            if missing {
                t.dim
            } else {
                t.ref_name(t.branch())
            },
        )
        .wrapping(Wrapping::None),
    );
    let details =
        column![heading, dim(t, shown_path.clone()).wrapping(Wrapping::None),].spacing(space::XXS);
    let line = row![
        dim(t, (index + 1).to_string())
            .width(Length::Fixed(t.cols(3)))
            .align_x(Alignment::End),
        widgets::tip(
            t,
            container(details).width(Length::Fill).clip(true),
            shown_path
        ),
    ]
    .spacing(space::M);
    let entry = if missing {
        let missing_row = row![
            line.width(Length::Fill),
            widgets::icon_button(
                t,
                "×",
                t.dim,
                "Remove from recent repositories",
                Message::ForgetRecent(path.to_path_buf()),
            ),
        ]
        .spacing(space::M)
        .align_y(Alignment::Center);
        container(missing_row)
            .padding(t.pad_x(6.0))
            .center_y(Length::Fill)
            .into()
    } else {
        widgets::list_row_flush(
            t,
            container(line).center_y(Length::Fill),
            false,
            Message::OpenRecent(path.to_path_buf()),
        )
    };
    let mut content = column![entry].height(Length::Fill);
    if !last {
        content = content.push(rule::horizontal(1).style(move |theme| rule::Style {
            color: t.border,
            ..rule::default(theme)
        }));
    }
    content.into()
}

fn recent_panel<'a>(
    t: &'a Tokens,
    recent: &'a [PathBuf],
    missing_folders: &'a HashSet<PathBuf>,
    scroll: ScrollPos,
    window_height: f32,
) -> Element<'a, Message> {
    let mut panel = column![widgets::panel_title(t, "RECENT", None)].spacing(space::M);
    if recent.is_empty() {
        panel = panel.push(widgets::empty_hint(
            t,
            "repositories you open will be listed here",
        ));
    } else {
        let row_height = t.row(2.9) + 3.0;
        #[allow(clippy::cast_precision_loss)] // The saved list holds at most 100 paths.
        let content_height = recent.len() as f32 * row_height;
        let max_height = (window_height * 0.32).clamp(row_height, 4.0 * row_height);
        let height = content_height.min(max_height);
        let pos = ScrollPos {
            across: 0.0,
            height,
            offset: scroll.offset.min(content_height - height),
            content: content_height,
        };
        let rail = scrollable::Scrollbar::new().width(6).scroller_width(6);
        let rail = if content_height > height {
            rail.spacing(space::S)
        } else {
            rail
        };
        let list = virtual_column(
            "gf-welcome-recents",
            recent.len(),
            row_height,
            pos,
            move |i| {
                let path = &recent[i];
                recent_row(
                    t,
                    path,
                    i,
                    missing_folders.contains(path),
                    i + 1 == recent.len(),
                )
            },
            |pos, _| Message::ScrollRecent(pos),
            rail,
        );
        panel = panel
            .push(container(list).height(Length::Fixed(height)))
            .push(dim(t, "Open by number at the command prompt"));
    }
    container(panel)
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .style(style::side_panel(t))
        .into()
}

pub fn view<'a>(
    t: &'a Tokens,
    recent: &'a [PathBuf],
    missing_folders: &'a HashSet<PathBuf>,
    scroll: ScrollPos,
    drop_hover: bool,
    git_missing: bool,
) -> Element<'a, Message> {
    responsive(move |size| {
        const CONTENT_WIDTH: f32 = 720.0;
        const SIDE_PADDING: f32 = 24.0;
        // A stable starting point keeps the buttons still as recent rows come and go.
        let top = (size.height * 0.14).clamp(20.0, 104.0);
        let drop_line = if drop_hover {
            colored(t, "▼ drop the folder to open it", t.success())
        } else {
            dim(t, "or drag a repository folder onto this window")
        };
        let mut content = column![
            column![logo::view(), mono(t, "Git Fast").size(t.display_size())]
                .spacing(space::M)
                .align_x(Alignment::Center),
        ];
        if git_missing {
            content = content.push(git_missing_banner(t));
        }
        let content = content
            .push(
                column![
                    row![
                        widgets::primary_button(
                            t,
                            "Open repository…",
                            Some("⌘O"),
                            Some(Message::Open)
                        ),
                        widgets::text_button(t, "Clone repository…", None, Some(Message::Clone)),
                    ]
                    .spacing(space::M)
                    .wrap()
                    .align_x(Alignment::Center),
                    drop_line,
                ]
                .spacing(space::M)
                .align_x(Alignment::Center),
            )
            .push(recent_panel(
                t,
                recent,
                missing_folders,
                scroll,
                size.height,
            ))
            .push(
                row![
                    widgets::toolbar_button(t, "GitHub ↗", None, Some(Message::OpenGitHub)),
                    row![dim(t, "Feedback & help"), support_button(t),]
                        .spacing(space::XS)
                        .align_y(Alignment::Center)
                        .wrap()
                        .align_x(Alignment::Center),
                ]
                .spacing(space::XL)
                .align_y(Alignment::Center)
                .wrap()
                .align_x(Alignment::Center),
            )
            .spacing(space::XXL)
            .align_x(Alignment::Center)
            .max_width(CONTENT_WIDTH);

        widgets::scroll(container(content).center_x(Length::Fill).padding(Padding {
            top,
            ..Padding::from([space::XXL, SIDE_PADDING])
        }))
    })
    .into()
}
