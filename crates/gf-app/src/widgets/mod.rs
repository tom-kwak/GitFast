//! Reusable terminal-style building blocks. Features compose these instead
//! of styling raw iced widgets, so the look stays consistent.

pub mod agent_logo;
pub mod code_editor;
pub mod drag;
pub mod dropdown;
pub mod file_search;
pub mod file_tree;
pub mod format;
pub mod found;
pub mod fuzzy;
mod gauge;
pub mod graph_canvas;
pub mod guide;
pub mod icon;
pub mod memo;
pub mod overflow;
pub mod pin;
pub mod pointer;
pub mod press;
pub mod reorder;
pub mod select_area;
pub mod selectable_line;
pub mod selectable_text;
pub mod shift;
pub mod spin;
pub mod splitter;
pub mod text_area;
pub mod trailing;
pub mod virtual_list;
pub mod withhold;

use crate::theme::space;
use iced::widget::{Text, button, column, container, row, scrollable, text, tooltip};
use iced::{Color, Element, Length, Padding};

use crate::theme::{TextWidth, Tokens, style};

pub use agent_logo::agent_logo;
pub use gauge::{Used, used_cols, used_view};
pub use spin::spinner;

pub(crate) const PUSH_ARROW: &str = "⇡";

/// UI text at the base size, in the look's text font ([`text_font`]):
/// monospace, or the system UI font. For code, hashes and anything aligned
/// by columns use [`code`].
///
/// Shortcut glyphs (`⌘⇧K`) are drawn in the platform's notation
/// ([`crate::platform::keys::local`]); the same holds for [`dim`].
pub fn mono<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(crate::platform::keys::local(s.into_fragment()))
        .font(text_font(t))
        .size(t.font_size)
}

/// The font of text outside code; text fields use it too.
pub fn text_font(t: &Tokens) -> iced::Font {
    if t.look.ui_font {
        crate::theme::font::UI
    } else {
        crate::platform::mono_font()
    }
}

/// [`text_font`] for titles: semibold where the look has a UI font.
pub fn title_font(t: &Tokens) -> iced::Font {
    let font = text_font(t);
    if t.look.ui_font {
        iced::Font {
            weight: iced::font::Weight::Semibold,
            ..font
        }
    } else {
        font
    }
}

/// `glyph` in `color`: a line icon where the look draws them and has one
/// for it, else the character.
pub fn glyph<'a, M: 'a>(t: &Tokens, glyph: &'a str, color: Color) -> Element<'a, M> {
    glyph_for(t, glyph, "", color)
}

/// [`glyph`] for one with several meanings: the icon it has before `word`,
/// which is not shown.
pub fn glyph_for<'a, M: 'a>(
    t: &Tokens,
    glyph: &'a str,
    word: &str,
    color: Color,
) -> Element<'a, M> {
    let mut chars = glyph.chars();
    if t.look.line_icons
        && let (Some(c), None) = (chars.next(), chars.next())
        && let Some(icon) = icon::icon(c, word, t.icon_size(), color)
    {
        return named(icon.into(), glyph, t.icon_size());
    }
    colored(t, glyph, color).into()
}

/// A line icon, which in a test build also carries its glyph, unseen, so a
/// screen test can point at it.
pub(crate) fn named<'a, M: 'a>(icon: Element<'a, M>, glyph: &str, size: f32) -> Element<'a, M> {
    if !cfg!(test) {
        return icon;
    }
    let name = text(glyph.to_owned()).size(size).color(Color::TRANSPARENT);
    iced::widget::stack![icon, name].into()
}

/// How wide a [`glyph`] is, about: what lines up with one goes by it.
pub fn mark_width(t: &Tokens) -> f32 {
    if t.look.line_icons {
        t.icon_size()
    } else {
        t.char_width()
    }
}

/// The `×` of a tab or a row, inside its button: an icon in `color` where
/// the look draws them, else text in the color the button's style gives.
pub fn close_mark<'a, M: 'a>(t: &Tokens, color: Color) -> Element<'a, M> {
    if t.look.line_icons {
        glyph(t, "×", color)
    } else {
        mono(t, "×").into()
    }
}

/// The text of a control with icon glyphs in it (`⇣ pull`, `actions ▾`):
/// as written, or with line icons in `color` where the look draws them.
/// The words take the color of the button around them.
pub fn label<'a, M: 'a>(t: &Tokens, written: &str, color: Color) -> Element<'a, M> {
    icon_text(t, &t.action(written), t.font_size, color, None)
}

/// Text with icon glyphs around it, its words exactly as written (a
/// branch: `⎇ main`): the glyphs become line icons in `icon_color` where
/// the look draws them. Without `text_color` the words take the color of
/// the button around them.
pub fn icon_text<'a, M: 'a>(
    t: &Tokens,
    written: &str,
    size: f32,
    icon_color: Color,
    text_color: Option<Color>,
) -> Element<'a, M> {
    icon_words(
        t,
        written,
        size,
        icon_color,
        text_color,
        text::Wrapping::None,
    )
}

/// [`icon_text`] whose words wrap as given.
fn icon_words<'a, M: 'a>(
    t: &Tokens,
    written: &str,
    size: f32,
    icon_color: Color,
    text_color: Option<Color>,
    wrapping: text::Wrapping,
) -> Element<'a, M> {
    let words = |s: &str| {
        mono(t, s.to_owned())
            .size(size)
            .color_maybe(text_color)
            .wrapping(wrapping)
    };
    if !t.look.line_icons {
        return words(written).into();
    }
    let (lead, rest, trail) = icon::split(written);
    let side = (size * 1.1).round();
    row![
        lead.and_then(|c| {
            icon::icon(c, rest, side, icon_color).map(|drawn| {
                // An icon alone needs its name; one beside words has them.
                if rest.is_empty() && trail.is_none() {
                    named(drawn.into(), &c.to_string(), side)
                } else {
                    drawn.into()
                }
            })
        }),
        (!rest.is_empty()).then(|| words(rest)),
        trail.and_then(|c| icon::icon(c, "", side, icon_color)),
    ]
    .spacing(space::S)
    .align_y(iced::Alignment::Center)
    .into()
}

/// Title of a floating window or dialog: `┌─ TITLE ` in `color` as a TUI
/// box starts, or a plain semibold title.
pub fn window_title<'a>(t: &Tokens, title: &str, color: Color) -> Text<'a> {
    if t.look.neutral_controls {
        let color = if color == t.accent() { t.fg } else { color };
        return colored(t, title.to_owned(), color)
            .font(title_font(t))
            .size(t.font_size + 1.0);
    }
    colored(t, format!("┌─ {title} "), color)
}

/// A line of a dialog: behind the box's `│` in a TUI, else as it is.
pub fn box_line(t: &Tokens, line: impl std::fmt::Display) -> String {
    if t.look.neutral_controls {
        line.to_string().trim_start().to_owned()
    } else {
        format!("│ {line}")
    }
}

/// The `▸` before the selected row of a list. A neutral look leaves it to
/// the row's highlight.
pub fn pointer_mark<'a>(t: &Tokens, selected: bool) -> Text<'a> {
    let shown = selected && !t.look.neutral_controls;
    colored(t, if shown { "▸" } else { " " }, t.accent())
}

/// The `›` before the current one of a list's choices; the others keep its
/// room, so the names line up in a proportional font too.
pub fn current_mark<'a, M: 'a>(t: &Tokens, current: bool) -> Element<'a, M> {
    container(glyph(t, if current { "›" } else { " " }, t.accent()))
        .width(Length::Fixed(t.glyph_width()))
        .into()
}

/// A thin line between two groups on a bar: `│`, or a short rule.
pub fn separator<'a, M: 'a>(t: &Tokens) -> Element<'a, M> {
    if !t.look.neutral_controls {
        return dim(t, "│").into();
    }
    container(iced::widget::space().width(1).height(t.font_size))
        .style(style::rule(t))
        .into()
}

/// Monospace text at the base size in every look: code, hashes, dates in
/// columns.
pub fn code<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(s.into_fragment())
        .font(crate::platform::mono_font())
        .size(t.font_size)
}

/// Monospace text in a color.
pub fn colored<'a>(t: &Tokens, s: impl text::IntoFragment<'a>, color: Color) -> Text<'a> {
    mono(t, s).color(color)
}

/// [`dim`], naming shortcuts as written even where the user moved them.
pub fn dim_as_is<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(crate::platform::keys::as_is(s.into_fragment()))
        .font(text_font(t))
        .size(t.small())
        .color(t.dim)
}

/// A name with the letters a filter matched (`marks`, by index) in the
/// accent and the rest in `base`. Letters of one color are one text: each
/// on its own costs a widget and loses the font's spacing.
pub fn marked_name<'a, M: 'a>(
    t: &Tokens,
    name: &str,
    marks: &[usize],
    base: Color,
) -> iced::widget::Row<'a, M> {
    iced::widget::Row::with_children(marked_runs(name, marks).into_iter().map(|(run, marked)| {
        colored(t, run, if marked { t.accent() } else { base })
            .wrapping(text::Wrapping::None)
            .into()
    }))
}

/// `name` cut where its letters turn from marked to unmarked or back.
fn marked_runs(name: &str, marks: &[usize]) -> Vec<(String, bool)> {
    let mut runs: Vec<(String, bool)> = Vec::new();
    for (i, c) in name.chars().enumerate() {
        let marked = marks.contains(&i);
        match runs.last_mut() {
            Some((run, last)) if *last == marked => run.push(c),
            _ => runs.push((c.into(), marked)),
        }
    }
    runs
}

/// Secondary (dim) text.
pub fn dim<'a>(t: &Tokens, s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(crate::platform::keys::local(s.into_fragment()))
        .font(text_font(t))
        .size(t.small())
        .color(t.dim)
}

/// The label of a text button: `[ label ⌘O ]` in the terminal look,
/// `label ⌘O` (shortcut smaller) in the modern one. `shortcut` is shown with
/// the label so it is discoverable without opening any help.
///
/// `label` is drawn as given ([`Tokens::action`] is the caller's), and
/// `color` is its color, for the icons a look may draw in it. `wrapping`:
/// a dialog's option wraps (a branch name may be wider than the box), a
/// bar's button does not.
fn button_label<'a, M: 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    color: Color,
    wrapping: text::Wrapping,
) -> Element<'a, M> {
    if t.look.bracketed_labels {
        let label = match shortcut {
            Some(k) => format!("[ {label} {k} ]"),
            None => format!("[ {label} ]"),
        };
        return mono(t, label).wrapping(wrapping).into();
    }
    let label = icon_words(t, label, t.font_size, color, None, wrapping);
    match shortcut {
        Some(k) => {
            let key = mono(t, k.to_owned()).size(t.small()).wrapping(wrapping);
            let key = if t.look.neutral_controls {
                key.color(t.dim)
            } else {
                key
            };
            row![label, key]
                .spacing(space::S)
                .align_y(iced::Alignment::Center)
                .into()
        }
        None => label,
    }
}

/// Text button (`[ Open ⌘O ]`, or a filled `Open ⌘O` in the modern look).
pub fn text_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on_press: Option<M>,
) -> Element<'a, M> {
    text_button_with_color(t, label, shortcut, t.accent(), on_press)
}

/// A text button with a semantic color chosen by the caller.
pub fn text_button_with_color<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    color: Color,
    on_press: Option<M>,
) -> Element<'a, M> {
    let shown = icon_color(t, color, on_press.is_some());
    button(button_label(
        t,
        &t.action(label),
        shortcut,
        shown,
        text::Wrapping::default(),
    ))
    .padding(t.look.button_padding)
    .style(style::text_button(t, color))
    .on_press_maybe(on_press)
    .into()
}

/// [`ghost_button`] low enough for a line of code, for buttons inside the
/// rows of a diff.
pub fn inline_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    color: Color,
    on_press: M,
) -> Element<'a, M> {
    inline_button_maybe(t, label, None, color, Some(on_press))
}

/// [`inline_button`] with a shortcut beside its label, disabled without a
/// message.
pub fn inline_button_maybe<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    color: Color,
    on_press: Option<M>,
) -> Element<'a, M> {
    button(button_label(
        t,
        &t.action(label),
        shortcut,
        icon_color(t, color, on_press.is_some()),
        text::Wrapping::None,
    ))
    .padding(inline_padding(t))
    .style(style::quiet_button(t, color))
    .on_press_maybe(on_press)
    .into()
}

fn inline_padding(t: &Tokens) -> Padding {
    let padding = t.look.button_padding;
    // A pixel of the row stays free around a filled button.
    let y = if t.look.neutral_controls { 1.0 } else { 2.0 };
    Padding {
        top: padding.top.min(y),
        bottom: padding.bottom.min(y),
        ..padding
    }
}

/// [`text_button`] whose label is or starts with a name (a branch, a
/// server, an address): written exactly as given in every look.
pub fn named_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = t.accent();
    let shown = icon_color(t, color, on_press.is_some());
    button(button_label(
        t,
        label,
        None,
        shown,
        text::Wrapping::default(),
    ))
    .padding(t.look.button_padding)
    .style(style::text_button(t, color))
    .on_press_maybe(on_press)
    .into()
}

/// The color a control in `color` draws its icon with.
fn icon_color(t: &Tokens, color: Color, enabled: bool) -> Color {
    if enabled { t.control(color) } else { t.dim }
}

/// The main action of a view, one per view (`Commit`): set apart from the
/// other buttons where the look has a solid button for it.
pub fn primary_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on_press: Option<M>,
) -> Element<'a, M> {
    if !t.look.neutral_controls {
        return text_button(t, label, shortcut, on_press);
    }
    let shown = if on_press.is_some() { t.bg } else { t.dim };
    // The key takes the button's text color: gray would be lost on the fill.
    let key = shortcut.map(|k| mono(t, k.to_owned()).size(t.small()));
    button(
        row![self::label(t, label, shown), key]
            .spacing(space::S)
            .align_y(iced::Alignment::Center),
    )
    .padding(t.look.button_padding)
    .style(style::primary_button(t))
    .on_press_maybe(on_press)
    .into()
}

/// Text button drawn in the error color, for destructive actions.
pub fn danger_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    on_press: Option<M>,
) -> Element<'a, M> {
    text_button_with_color(t, label, None, t.error(), on_press)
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

/// The number of local changes on the working tree's tab, as a yellow pill
/// ([`style::change_count`]).
pub fn change_count<'a, M: 'a>(t: &'a Tokens, count: usize, selected: bool) -> Element<'a, M> {
    container(
        mono(t, count.to_string())
            .size(t.small())
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([0.0, t.char_width() * 0.75]))
    .style(style::change_count(t, selected))
    .into()
}

/// A short status word beside a name (`EDITING`, `locked`), with how long
/// ago it began when that is known (`now`, `3m`). Small colored text in the
/// terminal look (`EDITING now`); in the modern one a small pill
/// in capitals (`EDITING`, set apart from names written in lower case) with
/// the age dim beside it, so the pill keeps its width as the age changes.
pub fn status_tag<'a, M: 'a>(
    t: &'a Tokens,
    word: String,
    age: Option<String>,
    color: Color,
) -> Element<'a, M> {
    let word = if t.look.paren_badges {
        word
    } else {
        word.to_uppercase()
    };
    name_tag(t, word, age, color)
}

/// [`status_tag`] for a name (`Claude 2m`): written as given in every look.
pub fn name_tag<'a, M: 'a>(
    t: &'a Tokens,
    name: String,
    age: Option<String>,
    color: Color,
) -> Element<'a, M> {
    if t.look.paren_badges {
        let text = match age {
            Some(age) => format!("{name} {age}"),
            None => name,
        };
        return colored(t, text, color).size(t.small()).into();
    }
    let pill = container(
        colored(t, name, color)
            .size((t.small() - 1.5).max(8.0))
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
    let color = icon_color(t, color, on_press.is_some());
    let side = t.icon_button_side();
    tip(
        t,
        button(container(self::glyph(t, glyph, color)).center(Length::Fill))
            .width(side)
            .height(side)
            .padding(0)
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
        .padding(t.pad_x(6.0))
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
        .padding(t.pad(1.0, 6.0))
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
            .padding(t.pad(2.0, 6.0))
            .style(style::tooltip(t)),
        tooltip::Position::Right,
    )
    .gap(6)
    .into()
}

/// Like [`tip_right`] for several lines laid out by the caller. It is large,
/// so it waits for the pointer to rest and passing over a list shows none.
pub fn details_right<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    details: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    details_beyond(t, content, details, 0.0)
}

/// Like [`details_right`] for content with `beyond` more at its right that
/// the details should not cover (buttons with hints of their own).
pub fn details_beyond<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    details: impl Into<Element<'a, M>>,
    beyond: f32,
) -> Element<'a, M> {
    tooltip(
        content,
        container(details)
            .padding(t.pad(8.0, 10.0))
            .style(style::tooltip(t)),
        tooltip::Position::Right,
    )
    .gap(12.0 + beyond)
    .delay(DETAILS_AFTER)
    .into()
}

/// How long the pointer rests before [`details_right`] shows.
pub const DETAILS_AFTER: std::time::Duration = std::time::Duration::from_millis(350);

/// Wraps an element with a hover tooltip.
pub fn tip<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    hint: String,
) -> Element<'a, M> {
    tooltip(
        content,
        container(dim(t, hint))
            .padding(t.pad(2.0, 6.0))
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
            .padding(t.pad(2.0, 6.0))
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
            .padding(t.pad(2.0, 6.0))
            .style(style::tooltip(t)),
        tooltip::Position::FollowCursor,
    )
    .into()
}

/// A panel's title line: `─ TITLE ` (dim, or `━ TITLE ` in `accent`) in the
/// terminal look, `Title` in the modern one.
pub fn panel_title<'a>(t: &Tokens, title: &str, accent: Option<Color>) -> Text<'a> {
    if t.look.neutral_controls {
        return mono(t, t.title(title)).font(title_font(t)).color(t.fg);
    }
    if t.look.sentence_case {
        let label = mono(t, t.title(title)).size(t.small());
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

/// Height of a panel's title line. As tall as a text button where the look
/// gives those room, so the titles of panels side by side are level whatever
/// controls they have.
fn header_height(t: &Tokens) -> Length {
    if t.look.neutral_controls {
        Length::Fixed((t.font_size * 1.9).round())
    } else {
        Length::Shrink
    }
}

/// A titled, bordered panel: `─ TITLE ─────` header over its content,
/// with a control at the right end of the title line (e.g. the section's
/// own collapse button; `space()` for none).
pub fn panel_with_action<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    panel_with_header(t, panel_title(t, &title, None), action, content)
}

/// [`panel_with_action`] with a title line of its own (e.g. part of it
/// in another color); `title` should start with `─ ` as [`panel_title`]'s does.
pub fn panel_with_header<'a, M: 'a>(
    t: &'a Tokens,
    title: impl Into<Element<'a, M>>,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let header = row![container(title).width(Length::Fill), action.into()]
        .height(header_height(t))
        .align_y(iced::Alignment::Center);
    container(column![header, content.into()].spacing(space::XS))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::panel(t))
        .into()
}

/// [`panel_with_action`] as tall as its content, for a section folded to a
/// line or two (the rest of the column takes the space).
pub fn panel_fit_with_action<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    action: impl Into<Element<'a, M>>,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let header = row![
        container(panel_title(t, &title, None)).width(Length::Fill),
        action.into()
    ]
    .height(header_height(t))
    .align_y(iced::Alignment::Center);
    container(column![header, content.into()].spacing(space::XS))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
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
    .height(header_height(t))
    .align_y(iced::Alignment::Center);
    container(column![header, content.into()].spacing(space::XS))
        .padding(t.look.panel_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::side_panel(t))
        .into()
}

/// A ghost button, for bars, headers and rows: like [`text_button`] (the
/// secondary one) but unfilled until hovered, so a row of them stays calm.
/// Never wraps: its bar keeps its height in a narrow window.
pub fn ghost_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on_press: Option<M>,
) -> Element<'a, M> {
    ghost_button_with_color(t, label, shortcut, t.accent(), on_press)
}

/// A ghost button with a semantic color chosen by the caller.
pub fn ghost_button_with_color<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    color: Color,
    on_press: Option<M>,
) -> Element<'a, M> {
    let shown = icon_color(t, color, on_press.is_some());
    button(button_label(
        t,
        &t.action(label),
        shortcut,
        shown,
        text::Wrapping::None,
    ))
    .padding(t.look.button_padding)
    .clip(true)
    .style(style::quiet_button(t, color))
    .on_press_maybe(on_press)
    .into()
}

/// A checkbox and its words, for a choice in a form or a filter. Settings
/// that take effect on their own are switches instead.
pub fn check<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    checked: bool,
    on_press: Option<M>,
) -> Element<'a, M> {
    let side = (t.font_size + 2.0).round();
    let mark = checked.then(|| glyph(t, "✓", t.bg));
    let boxed = container(mark.unwrap_or_else(|| iced::widget::space().into()))
        .center_x(side)
        .center_y(side)
        .style(style::check_box(t, checked));
    // A screen test reads the state from the mark.
    let boxed = named(boxed.into(), if checked { "■" } else { "□" }, side);
    button(
        row![boxed, mono(t, t.action(label))]
            .spacing(space::S)
            .align_y(iced::Alignment::Center),
    )
    .padding(t.pad(1.0, space::XS))
    .style(style::quiet_button(t, t.fg))
    .on_press_maybe(on_press)
    .into()
}

/// A button that stays lit while what it turns on is on (a search option,
/// blame).
pub fn toggle_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &str,
    shortcut: Option<&str>,
    on: bool,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = if on { t.fg } else { t.dim };
    button(button_label(
        t,
        &t.action(label),
        shortcut,
        color,
        text::Wrapping::None,
    ))
    .padding(t.look.button_padding)
    .style(style::mode_toggle(t, on))
    .on_press_maybe(on_press)
    .into()
}

/// The track around a few [`style::segment_button`]s of which one is chosen.
pub fn segmented<'a, M: 'a>(
    t: &'a Tokens,
    choices: impl IntoIterator<Item = Element<'a, M>>,
) -> Element<'a, M> {
    container(iced::widget::Row::with_children(choices).spacing(space::XXS))
        .padding(space::XXS)
        .style(style::segment_track(t))
        .into()
}

/// A tab that switches what a view shows: `content` with a line of `accent`
/// under it while it is the one shown. The line takes no room of its own.
pub fn underlined<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    accent: Color,
    selected: bool,
) -> Element<'a, M> {
    let content = content.into();
    if !selected {
        return content;
    }
    let line = container(iced::widget::space().width(Length::Fill).height(2))
        .style(move |_: &iced::Theme| container::Style::default().background(accent));
    iced::widget::stack![
        content,
        container(line)
            .align_bottom(Length::Fill)
            .width(Length::Fill)
    ]
    .into()
}

/// [`panel_with_action`] with a colored border and title and no control,
/// e.g. `━ LOCAL CHANGES`.
pub fn accent_panel<'a, M: 'a>(
    t: &'a Tokens,
    title: String,
    accent: Color,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let title = container(panel_title(t, &title, Some(accent))).center_y(header_height(t));
    container(column![title, content.into()].spacing(space::XS))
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
    .height(header_height(t))
    .align_y(iced::Alignment::Center);
    container(column![header, content].spacing(space::XS))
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
    let mut stack = column![].spacing(space::XS).height(Length::Fill);
    for tab in tabs {
        let arrow_color = if tab.current { t.accent() } else { t.dim };
        let mut col = column![glyph(t, arrow, arrow_color)]
            .spacing(0)
            .align_x(iced::Alignment::Center);
        for ch in tab.label.chars() {
            col = col.push(dim(t, ch.to_string()));
        }
        stack = stack.push(tip(
            t,
            button(col)
                .width(Length::Fixed(t.font_size * 1.8))
                .padding(Padding::from([space::S, space::XXS]))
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
            .padding(t.pad(2.0, 6.0))
            .style(style::row_button(t, false))
            .on_press(on_press),
        hint.into(),
    )
}

/// A vertical scroll area with a thin, terminal-like scrollbar.
pub fn scroll<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    vertical_scroll(content).height(Length::Fill).into()
}

/// [`scroll`] as tall as its content, up to `max`: a window around it is no
/// taller than what it lists.
pub fn scroll_up_to<'a, M: 'a>(content: impl Into<Element<'a, M>>, max: f32) -> Element<'a, M> {
    container(vertical_scroll(content)).max_height(max).into()
}

/// [`scroll`] to be given an id and a height.
pub fn vertical_scroll<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
) -> iced::widget::Scrollable<'a, M> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .width(Length::Fill)
}

/// One-line hint shown in place of an empty list, telling the user what
/// would fill it (docs/DEVELOPMENT.md §4-3, "empty states guide").
pub fn empty_hint<'a, M: 'a>(t: &Tokens, hint: impl Into<String>) -> Element<'a, M> {
    container(dim(t, format!("  {}", t.action(&hint.into()))))
        .padding(Padding::from([space::XS, 0.0]))
        .into()
}

/// Braille spinner frames for in-progress work.
pub const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner_frame(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

/// Label/value pair for the status line: `⎇ main`.
pub fn status_item<'a, M: 'a>(
    t: &Tokens,
    icon: &'a str,
    value: String,
    color: Color,
) -> Element<'a, M> {
    let value = colored(t, value, t.ref_name(color)).wrapping(text::Wrapping::None);
    row![glyph(t, icon, t.dim), value]
        .spacing(space::XS)
        .align_y(iced::Alignment::Center)
        .into()
}

/// Line counts for [`file_entry`]: `None` = unknown (nothing shown),
/// `Some(None)` = binary, `Some(Some(c))` = `+added −removed`.
pub type EntryCounts = Option<Option<gf_git::LineCounts>>;

fn counts_text(counts: EntryCounts) -> Option<(String, String)> {
    match counts? {
        Some(c) => Some((format!("+{}", c.added), format!("−{}", c.removed))),
        None => Some(("bin".into(), String::new())),
    }
}

/// One file in a list, the same everywhere (commit files, working tree):
/// `M  main.rs  +3 −1  src/app` — status code, file name, line counts,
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
        self::code(t, code.to_owned()).color(code_color),
        file_entry_details(t, file_name_label(path), path.parent(), counts),
    ]
    .spacing(t.gap(6.0))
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
        .spacing(t.gap(6.0))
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
                .spacing(space::XS),
            );
        }
        None => {}
    }
    if let Some(dir) = directory.filter(|d| !d.as_os_str().is_empty()) {
        line = line.push(dim(t, dir.display().to_string()).wrapping(Wrapping::None));
    }
    line
}

/// What [`file_entry`] needs (for horizontal scrolling).
pub fn file_entry_width(path: &std::path::Path, counts: EntryCounts) -> TextWidth {
    let stats = counts_text(counts).map_or_else(TextWidth::default, |(a, r)| {
        TextWidth::of(&a) + TextWidth::of(&r) + TextWidth::cols(2)
    });
    // code + gaps + name + stats + folder
    TextWidth::cols(6) + TextWidth::of(&path.display().to_string()) + stats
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
        .font(crate::platform::mono_font())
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
    fn a_marked_name_is_cut_only_where_its_color_changes() {
        let run = |s: &str, marked| (s.to_owned(), marked);
        assert_eq!(marked_runs("main", &[]), [run("main", false)]);
        assert_eq!(
            marked_runs("기능/login", &[0, 1, 4]),
            [
                run("기능", true),
                run("/l", false),
                run("o", true),
                run("gin", false)
            ]
        );
        assert_eq!(marked_runs("", &[0]), []);
    }

    #[test]
    fn entry_counts_text() {
        let c = |a, r| {
            Some(Some(gf_git::LineCounts {
                added: a,
                removed: r,
            }))
        };
        assert_eq!(counts_text(c(3, 1)), Some(("+3".into(), "−1".into())));
        assert_eq!(counts_text(Some(None)), Some(("bin".into(), String::new())));
        assert_eq!(counts_text(None), None);
    }

    #[test]
    fn entry_width_counts_name_stats_and_folder() {
        let width = |path: &str, counts| file_entry_width(std::path::Path::new(path), counts);
        let p = "src/app/main.rs";
        let counts = Some(Some(gf_git::LineCounts {
            added: 12,
            removed: 3,
        }));
        assert!(width(p, counts).columns > width(p, None).columns);
        assert!(width(p, counts).em > width(p, None).em);
        // Hangul file names are double width.
        assert!(width("문서.md", None).columns > width("ab.md", None).columns);
    }

    /// Too narrow cuts the row, much too wide leaves a list that scrolls
    /// sideways over nothing.
    #[test]
    fn a_proportional_name_is_not_measured_in_monospace_columns() {
        let path = std::path::Path::new("crates/gf-app/src/features/diff_view/files.rs");
        let studio = crate::theme::preset("studio-dark");
        let width = file_entry_width(path, None);
        assert!(studio.text_width(width) < studio.cols(width.columns) * 0.92);
    }
}
