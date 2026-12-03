//! Reusable terminal-style building blocks. Features compose these instead
//! of styling raw iced widgets, so the look stays consistent.

pub mod drag;
pub mod dropdown;
pub mod file_search;
pub mod file_tree;
pub mod format;
pub mod fuzzy;
pub mod graph_canvas;
pub mod memo;
pub mod pointer;
pub mod press;
pub mod reorder;
pub mod selectable_line;
pub mod shift;
pub mod splitter;
pub mod virtual_list;

use iced::widget::{Text, button, column, container, row, scrollable, text, tooltip};
use iced::{Color, Element, Length, Padding};

use crate::theme::{Tokens, style};

pub(crate) const PUSH_ARROW: &str = "⇡";

/// Text at the base size: monospace in the terminal look, the system UI
/// font in the modern one ([`crate::theme::Look::ui_font`]). For code,
/// hashes and anything aligned by columns use [`code`].
///
/// Shortcut glyphs (`⌘⇧K`) are drawn in the platform's notation
/// ([`crate::platform::keys::local`]); the same holds for [`dim`].
pub fn mono<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    in_look_font(
        t,
        text(crate::platform::keys::local(s.into_fragment())).size(t.font_size),
    )
}

/// Monospace text at the base size in every look: code, hashes, dates in
/// columns.
pub fn code<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(s.into_fragment()).size(t.font_size)
}

/// `label` in the look's text font.
fn in_look_font<'a>(t: &Tokens, label: Text<'a>) -> Text<'a> {
    if t.look.ui_font {
        label.font(crate::platform::ui_font())
    } else {
        label
    }
}

/// Monospace text in a color.
pub fn colored<'a>(t: &Tokens, s: impl text::IntoFragment<'a>, color: Color) -> Text<'a> {
    mono(t, s).color(color)
}

/// [`dim`], naming shortcuts as written even where the user moved them.
pub fn dim_as_is<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    in_look_font(
        t,
        text(crate::platform::keys::as_is(s.into_fragment()))
            .size(t.small())
            .color(t.dim),
    )
}

/// Secondary (dim) text.
pub fn dim<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    in_look_font(
        t,
        text(crate::platform::keys::local(s.into_fragment()))
            .size(t.small())
            .color(t.dim),
    )
}

/// Text in the font the look gives controls: the system UI font in the
/// modern look, monospace otherwise. For button labels and tab titles, not
/// for code, hashes or paths.
pub fn control_text<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    mono(t, s)
}

/// The label of a text button: `[ label ⌘O ]` in the terminal look,
/// `label ⌘O` (shortcut fainter) in the modern one. `shortcut` is shown with
/// the label so it is discoverable without opening any help.
pub(crate) fn button_label<'a, M: 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    color: Color,
) -> Element<'a, M> {
    if t.look.brackets {
        let label = match shortcut {
            Some(k) => format!("[ {label} {k} ]"),
            None => format!("[ {label} ]"),
        };
        return mono(t, label).into();
    }
    let label = control_text(t, label.to_owned());
    match shortcut {
        Some(k) => row![
            label,
            mono(t, k.to_owned())
                .size(t.small())
                .color(Color { a: 0.6, ..color }),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center)
        .into(),
        None => label.into(),
    }
}

/// Text button (`[ Open ⌘O ]`, or a filled `Open ⌘O` in the modern look).
pub fn text_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = t.accent();
    button(button_label(t, label, shortcut, color))
        .padding(t.look.button_padding)
        .style(style::text_button(t, color))
        .on_press_maybe(on_press)
        .into()
}

/// Text button drawn in the error color, for destructive actions.
pub fn danger_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = t.error();
    button(button_label(t, label, None, color))
        .padding(t.look.button_padding)
        .style(style::text_button(t, color))
        .on_press_maybe(on_press)
        .into()
}

/// A ref badge as the history writes it, `(main) `: kept as text in the
/// terminal look, drawn as a filled pill over the same columns in the
/// modern one (the parentheses become the pill's ends, the trailing space
/// the gap after it).
pub fn badge<'a, M: 'a>(t: &'a Tokens, written: &str, color: Color) -> Element<'a, M> {
    let label = written.strip_prefix('(').and_then(|s| s.strip_suffix(") "));
    match label {
        Some(label) if !t.look.paren_badges => row![
            container(colored(t, label.to_owned(), color).wrapping(text::Wrapping::None))
                .padding(Padding::from([0.0, t.char_width()]))
                .style(style::badge(t, color)),
            iced::widget::space().width(Length::Fixed(t.char_width())),
        ]
        .into(),
        _ => colored(t, written.to_owned(), color)
            .wrapping(text::Wrapping::None)
            .into(),
    }
}

/// A short status word beside a name (`EDITING`, `locked`), with how long
/// ago it began when that is known (`now`, `3m`). Small colored text in the
/// terminal look (`EDITING now`); in the modern one a small semibold pill
/// in capitals (`EDITING`, set apart from names written in lower case) with
/// the age dim beside it, so the pill keeps its width as the age changes.
pub fn status_tag<'a, M: 'a>(
    t: &'a Tokens,
    word: String,
    age: Option<String>,
    color: Color,
) -> Element<'a, M> {
    if t.look.paren_badges {
        let text = match age {
            Some(age) => format!("{word} {age}"),
            None => word,
        };
        return colored(t, text, color).size(t.small()).into();
    }
    let pill = container(
        colored(t, word.to_uppercase(), color)
            .size((t.small() - 1.5).max(8.0))
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..crate::platform::ui_font()
            })
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([0.0, t.char_width() * 0.6]))
    .style(style::badge(t, color));
    match age {
        Some(age) => row![pill, dim(t, age).wrapping(text::Wrapping::None)]
            .spacing(t.char_width() * 0.5)
            .align_y(iced::Alignment::Center)
            .into(),
        None => pill.into(),
    }
}

/// Small one-glyph action button with a tooltip explaining it (row actions
/// such as stage `+` / unstage `−` / discard `↺`).
pub fn icon_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    glyph: &'a str,
    color: Color,
    hint: impl Into<String>,
    on_press: M,
) -> Element<'a, M> {
    icon_button_maybe(t, glyph, color, hint, Some(on_press))
}

/// [`icon_button`] that is disabled (dimmed, not clickable) without a
/// message, e.g. "move up" on the first row. It keeps its place so the
/// rows stay aligned.
pub fn icon_button_maybe<'a, M: Clone + 'a>(
    t: &'a Tokens,
    glyph: &'a str,
    color: Color,
    hint: impl Into<String>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = if on_press.is_some() { color } else { t.dim };
    tip(
        t,
        button(mono(t, glyph))
            .padding(Padding::from([1, 5]))
            .style(style::glyph_button(t, color))
            .on_press_maybe(on_press),
        hint.into(),
    )
}

/// Like [`list_row`] but without vertical padding and filling the row
/// height, so content such as graph lines can reach the row edges.
pub fn list_row_flush<'a, M: Clone + 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    button(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([0, 6]))
        .style(style::row_button(t, selected))
        .on_press(on_press)
        .into()
}

/// A whole-row clickable list item (large hit target, hover highlight).
pub fn list_row<'a, M: Clone + 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    button(content)
        .width(Length::Fill)
        .padding(Padding::from([1, 6]))
        .style(style::row_button(t, selected))
        .on_press(on_press)
        .into()
}

/// Like [`tip`], shown to the right (menus, where below would cover the next entry).
pub fn tip_right<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: String,
) -> Element<'a, M> {
    if hint.is_empty() {
        return content.into();
    }
    tooltip(
        content,
        container(dim(t, hint))
            .padding(Padding::from([2, 6]))
            .style(style::tooltip(t)),
        tooltip::Position::Right,
    )
    .gap(6)
    .into()
}

/// Wraps an element with a hover tooltip.
pub fn tip<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: String,
) -> Element<'a, M> {
    tooltip(
        content,
        container(dim(t, hint))
            .padding(Padding::from([2, 6]))
            .style(style::tooltip(t)),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .into()
}

/// Like [`tip`], shown above: for controls at the bottom of a panel, or
/// right above a panel whose header it would cover.
pub fn tip_top<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: String,
) -> Element<'a, M> {
    tooltip(
        content,
        container(dim(t, hint))
            .padding(Padding::from([2, 6]))
            .style(style::tooltip(t)),
        tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

/// Like [`tip`], but shown at the mouse and moving with it. For wide rows
/// (a line of code), where "below the middle" lands far from the pointer.
pub fn tip_at_cursor<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: String,
) -> Element<'a, M> {
    tooltip(
        content,
        container(dim(t, hint))
            .padding(Padding::from([2, 6]))
            .style(style::tooltip(t)),
        tooltip::Position::FollowCursor,
    )
    .into()
}

/// A titled, bordered panel: `─ TITLE ─────` header over its content.
pub fn panel<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    container(column![panel_title(t, &title, None), content.into()].spacing(4))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::panel(t))
        .into()
}

/// A panel's title line: `─ TITLE ` (dim, or `━ TITLE ` in `accent`) in the
/// terminal look, a semibold `Title` in the modern one.
pub fn panel_title<'a>(t: &Tokens, title: &str, accent: Option<Color>) -> Text<'a> {
    if t.look.sentence_case {
        let label = mono(t, t.title(title)).size(t.small()).font(iced::Font {
            weight: iced::font::Weight::Semibold,
            ..crate::platform::ui_font()
        });
        return match accent {
            Some(color) => label.color(color),
            None => label.color(style::tint(t.dim, t.fg, 0.4)),
        };
    }
    match accent {
        Some(color) => colored(t, format!("━ {title} "), color).size(t.small()),
        None => dim(t, format!("─ {title} ")),
    }
}

/// [`panel`] with a control at the right end of its title line (e.g. the
/// section's own collapse button).
pub fn panel_with_action<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    panel_with_header(t, panel_title(t, &title, None), action, content)
}

/// [`panel_with_action`] with a title line of its own (e.g. part of it
/// in another color); `title` should start with `─ ` as [`panel`]'s does.
pub fn panel_with_header<'a, M: 'a>(
    t: &'a Tokens,
    title: impl Into<Element<'a, M>>,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let header =
        row![container(title).width(Length::Fill), action.into()].align_y(iced::Alignment::Center);
    container(column![header, content.into()].spacing(4))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::panel(t))
        .into()
}

/// [`panel_with_action`] for the side bar (refs, worktrees): set apart from
/// the main area by the surface color in the modern look.
pub fn side_panel<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let header = row![
        container(panel_title(t, &title, None)).width(Length::Fill),
        action.into()
    ]
    .align_y(iced::Alignment::Center);
    container(column![header, content.into()].spacing(4))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::side_panel(t))
        .into()
}

/// The font text inputs type in: the look's text font (system UI font in
/// the modern look). The command line keeps monospace.
pub fn input_font(t: &Tokens) -> iced::Font {
    if t.look.ui_font {
        crate::platform::ui_font()
    } else {
        crate::platform::mono_font()
    }
}

/// A toolbar button: like [`text_button`], but resting unfilled in the
/// modern look so a row of them stays calm.
pub fn toolbar_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = t.accent();
    button(button_label(t, label, shortcut, color))
        .padding(t.look.button_padding)
        .style(style::quiet_button(t, color))
        .on_press_maybe(on_press)
        .into()
}

/// [`panel`] with a colored border and title, e.g. `━ LOCAL CHANGES`.
pub fn accent_panel<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    accent: Color,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    container(column![panel_title(t, &title, Some(accent)), content.into()].spacing(4))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::accent_panel(t, accent))
        .into()
}

/// Accent panel with a compact control beside the title.
pub fn accent_panel_with_action<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    accent: Color,
    action: Element<'a, M>,
    content: Element<'a, M>,
) -> Element<'a, M> {
    let header = row![
        panel_title(t, &title, Some(accent)).width(Length::Fill),
        action,
    ]
    .align_y(iced::Alignment::Center);
    container(column![header, content].spacing(4))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::accent_panel(t, accent))
        .into()
}

/// One tab of a [`collapsed_strips`] stack.
pub struct StripTab<'a, M> {
    pub label: &'a str,
    pub hint: String,
    pub on_press: M,
    /// The tab the panel's own toggle reopens; its arrow is lit.
    pub current: bool,
}

/// Closed side panel with several tabs: thin strips stacked at the top,
/// each as tall as its name written vertically; a click opens that tab.
pub fn collapsed_strips<'a, M: Clone + 'a>(
    t: &'a Tokens,
    arrow: &'a str,
    tabs: Vec<StripTab<'a, M>>,
) -> Element<'a, M> {
    let mut stack = column![].spacing(4).height(Length::Fill);
    for tab in tabs {
        let arrow_color = if tab.current { t.accent() } else { t.dim };
        let mut col = column![colored(t, arrow, arrow_color)]
            .spacing(0)
            .align_x(iced::Alignment::Center);
        for ch in tab.label.chars() {
            col = col.push(dim(t, ch.to_string()));
        }
        stack = stack.push(tip(
            t,
            button(col)
                .width(Length::Fixed(t.font_size * 1.8))
                .padding(Padding::from([6, 2]))
                .style(style::row_button(t, false))
                .on_press(tab.on_press),
            tab.hint,
        ));
    }
    stack.into()
}

/// Full-width button standing in for a closed panel above or below the content.
pub fn collapsed_bar<'a, M: Clone + 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: &str,
    on_press: M,
) -> Element<'a, M> {
    tip(
        t,
        button(content)
            .clip(true)
            .width(Length::Fill)
            .padding(Padding::from([2, 6]))
            .style(style::row_button(t, false))
            .on_press(on_press),
        hint.into(),
    )
}

/// A vertical scroll area with a thin, terminal-like scrollbar.
pub fn scroll<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// One-line hint shown in place of an empty list, telling the user what
/// would fill it (PLAN.md §4-2, "empty states guide").
pub fn empty_hint<'a, M: 'a>(t: &Tokens, hint: impl Into<String>) -> Element<'a, M> {
    container(dim(t, format!("  {}", hint.into())))
        .padding(Padding::from([4, 0]))
        .into()
}

/// Braille spinner frames for in-progress work.
pub const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner_frame(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

/// Label/value pair for the status line: `⎇ main`.
pub fn segment<'a, M: 'a>(
    t: &Tokens,
    icon: &'a str,
    value: String,
    color: Color,
) -> Element<'a, M> {
    row![dim(t, icon), colored(t, value, color)]
        .spacing(4)
        .into()
}

/// Line counts for [`file_entry`]: `None` = unknown (nothing shown),
/// `Some(None)` = binary, `Some(Some(c))` = `+added -removed`.
pub type EntryCounts = Option<Option<gf_git::LineCounts>>;

fn counts_text(counts: EntryCounts) -> Option<(String, String)> {
    match counts? {
        Some(c) => Some((format!("+{}", c.added), format!("-{}", c.removed))),
        None => Some(("bin".into(), String::new())),
    }
}

/// One file in a list, the same everywhere (commit files, working tree):
/// `M  main.rs  +3 -1  src/app` — status code, file name, line counts,
/// then the folder dimmed.
/// Color of a one-letter change code (`A`, `M`, `D`, ...), the same in
/// the working tree and in commit file lists.
pub fn change_color(t: &Tokens, code: char) -> Color {
    match code {
        'A' | '?' => t.added(),
        'D' => t.removed(),
        'M' | 'T' => t.warning(),
        'R' | 'C' => t.accent(),
        'U' => t.error(),
        _ => t.dim,
    }
}

pub(crate) fn file_name_label(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub fn file_entry<'a, M: 'a>(
    t: &Tokens,
    code: &str,
    code_color: Color,
    path: &std::path::Path,
    counts: EntryCounts,
) -> iced::widget::Row<'a, M> {
    row![
        colored(t, code.to_owned(), code_color),
        file_entry_details(t, file_name_label(path), path.parent(), counts),
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center)
}

/// Name and change counts, placed after the status and any tree indentation.
pub fn file_entry_details<'a, M: 'a>(
    t: &Tokens,
    name: String,
    directory: Option<&std::path::Path>,
    counts: EntryCounts,
) -> iced::widget::Row<'a, M> {
    use iced::widget::text::Wrapping;
    let mut line = row![mono(t, name).wrapping(Wrapping::None)]
        .spacing(6)
        .align_y(iced::Alignment::Center);
    match counts_text(counts) {
        Some((added, removed)) if removed.is_empty() => {
            line = line.push(dim(t, added).wrapping(Wrapping::None));
        }
        Some((added, removed)) => {
            line = line.push(
                row![
                    colored(t, added, t.added()).wrapping(Wrapping::None),
                    colored(t, removed, t.removed()).wrapping(Wrapping::None),
                ]
                .spacing(4),
            );
        }
        None => {}
    }
    if let Some(dir) = directory.filter(|d| !d.as_os_str().is_empty()) {
        line = line.push(dim(t, dir.display().to_string()).wrapping(Wrapping::None));
    }
    line
}

/// Monospace columns [`file_entry`] needs (for horizontal scrolling).
pub fn file_entry_columns(path: &std::path::Path, counts: EntryCounts) -> usize {
    let stats = counts_text(counts).map_or(0, |(a, r)| a.len() + r.len() + 2);
    // code + gaps + name + stats + folder
    2 + 2 + virtual_list::columns(&path.display().to_string()) + stats + 2
}

/// One syntax-highlighted line (tabs shown as four spaces), not wrapped:
/// `line` colored by `spans`, which were made from it.
pub fn highlighted_line<'a, M: 'a>(
    t: &'a Tokens,
    spans: &'a crate::highlight::Spans,
    line: &'a str,
) -> Element<'a, M> {
    let mut tokens = spans.iter(line).peekable();
    let mut out = Vec::new();
    while let Some((tone, s)) = tokens.next() {
        let s = if tokens.peek().is_none() {
            format::code_line(s)
        } else {
            format::code_text(s)
        };
        out.push(iced::widget::span::<(), iced::Font>(s).color(t.tone(tone)));
    }
    iced::widget::rich_text(out)
        .size(t.font_size)
        .wrapping(iced::widget::text::Wrapping::None)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_label_uses_last_path_component() {
        assert_eq!(file_name_label(std::path::Path::new("lib.rs")), "lib.rs");
        assert_eq!(
            file_name_label(std::path::Path::new("src/lib.rs")),
            "lib.rs"
        );
    }

    #[test]
    fn file_name_label_falls_back_to_path_without_last_component() {
        assert_eq!(file_name_label(std::path::Path::new("/")), "/");
    }

    #[test]
    fn entry_counts_text() {
        let c = |a, r| {
            Some(Some(gf_git::LineCounts {
                added: a,
                removed: r,
            }))
        };
        assert_eq!(counts_text(c(3, 1)), Some(("+3".into(), "-1".into())));
        assert_eq!(counts_text(Some(None)), Some(("bin".into(), String::new())));
        assert_eq!(counts_text(None), None);
    }

    #[test]
    fn entry_width_counts_name_stats_and_folder() {
        let p = std::path::Path::new("src/app/main.rs");
        assert!(
            file_entry_columns(
                p,
                Some(Some(gf_git::LineCounts {
                    added: 12,
                    removed: 3
                }))
            ) > file_entry_columns(p, None)
        );
        // Hangul file names are double width.
        assert!(
            file_entry_columns(std::path::Path::new("문서.md"), None)
                > file_entry_columns(std::path::Path::new("ab.md"), None)
        );
    }
}
