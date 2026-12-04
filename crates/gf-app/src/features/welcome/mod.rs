//! Empty state shown when no repository is open: how to open one, recent
//! repositories, and the most useful shortcuts (PLAN.md §4-2).

mod logo;

use std::collections::HashSet;
use std::path::PathBuf;

use iced::widget::{Column, column, container, responsive, row};
use iced::{Alignment, Element, Length, Padding};

use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, format, mono};

#[derive(Debug, Clone)]
pub enum Message {
    OpenRecent(PathBuf),
    ForgetRecent(PathBuf),
    /// The open-repository window.
    Open,
    /// The clone dialog, ready for a URL.
    Clone,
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
                "then restart gf — or give git's full path in Settings (⌘,) → TOOLS"
            ),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(4)
    .into()
}

fn recent_panel<'a>(
    t: &'a Tokens,
    recent: &[PathBuf],
    missing_folders: &HashSet<PathBuf>,
    narrow: bool,
) -> Element<'a, Message> {
    let mut recent_list = Column::new()
        .spacing(4)
        .push(widgets::panel_title(t, "RECENT", None));
    if recent.is_empty() {
        recent_list = recent_list.push(widgets::empty_hint(
            t,
            "repositories you open will be listed here",
        ));
    }
    for (i, path) in recent.iter().take(10).enumerate() {
        let missing = missing_folders.contains(path);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let line = row![
            dim(t, format!("{:>2}", i + 1)),
            column![
                colored(t, name, if missing { t.dim } else { t.branch() }),
                dim(t, format::tilde(path)),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(10);
        let entry: Element<'_, Message> = if missing {
            let actions = row![
                colored(t, "Folder not found", t.warning()),
                widgets::text_button(
                    t,
                    "Remove from list",
                    None,
                    Some(Message::ForgetRecent(path.clone()))
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap();
            let missing_row: Element<'_, _> = if narrow {
                column![line, actions].spacing(6).into()
            } else {
                row![line.width(Length::Fill), actions]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .into()
            };
            container(missing_row).padding([2, 6]).into()
        } else {
            widgets::list_row(t, line, false, Message::OpenRecent(path.clone()))
        };
        recent_list = recent_list.push(entry);
    }

    if !recent.is_empty() {
        recent_list = recent_list.push(dim(t, "Open by number at the command prompt"));
    }
    container(recent_list)
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .style(style::side_panel(t))
        .into()
}

pub fn view<'a>(
    t: &'a Tokens,
    recent: &'a [PathBuf],
    missing_folders: &'a HashSet<PathBuf>,
    drop_hover: bool,
    git_missing: bool,
) -> Element<'a, Message> {
    responsive(move |size| {
        const CONTENT_WIDTH: f32 = 720.0;
        const SIDE_PADDING: f32 = 24.0;
        // A stable starting point keeps the buttons still as recent rows come and go.
        let top = (size.height * 0.14).clamp(20.0, 104.0);
        let content_width = (size.width - 2.0 * SIDE_PADDING).min(CONTENT_WIDTH);
        let narrow = content_width < t.cols(76);
        let drop_line = if drop_hover {
            colored(t, "▼ drop the folder to open it", t.success())
        } else {
            dim(t, "or drag a repository folder onto this window")
        };
        let mut content = column![
            column![logo::view(t), mono(t, "Git Fast").size(t.font_size * 1.8)]
                .align_x(Alignment::Center),
        ];
        if git_missing {
            content = content.push(git_missing_banner(t));
        }
        let content = content
            .push(
                column![
                    row![
                        widgets::text_button(
                            t,
                            "Open repository…",
                            Some("⌘O"),
                            Some(Message::Open)
                        ),
                        widgets::text_button(t, "Clone repository…", None, Some(Message::Clone)),
                    ]
                    .spacing(8)
                    .wrap()
                    .align_x(Alignment::Center),
                    drop_line,
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .push(recent_panel(t, recent, missing_folders, narrow))
            .push(dim(t, "⌘L command prompt  ·  ⌘J command log"))
            .spacing(24)
            .align_x(Alignment::Center)
            .max_width(CONTENT_WIDTH);

        widgets::scroll(container(content).center_x(Length::Fill).padding(Padding {
            top,
            ..Padding::from([24.0, SIDE_PADDING])
        }))
    })
    .into()
}
