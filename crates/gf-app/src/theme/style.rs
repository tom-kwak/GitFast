//! Widget style functions built from [`Tokens`]. Corners, fills and
//! shadows follow the theme's [`Look`](super::Look): square, 1px borders and
//! no shadows in the terminal look, rounded and softly filled in the modern
//! one. Either way hover and pressed states stay clear so every clickable
//! thing visibly reacts (PLAN.md §4-2).

use gf_core::model::LineKind;
use iced::widget::{button, checkbox, container, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use super::Tokens;

/// Border of a docked panel: always square, since panels meet edge to edge.
fn square(color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: 0.0.into(),
    }
}

/// Border of a floating box (dialog, popup, tooltip), rounded as the
/// look says.
pub fn box_border(t: &Tokens, color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: t.look.radius.into(),
    }
}

/// Border of a control (button, tab, row, input, badge, focus ring), rounded
/// as the look says.
pub fn control_border(t: &Tokens, color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: t.look.control_radius.into(),
    }
}

/// The shadow under a floating box, if the look casts one.
fn floating_shadow(t: &Tokens) -> Shadow {
    if !t.look.shadow {
        return Shadow::default();
    }
    Shadow {
        color: Color {
            a: if t.dark { 0.45 } else { 0.16 },
            ..Color::BLACK
        },
        offset: Vector::new(0.0, 6.0),
        blur_radius: 24.0,
    }
}

/// A modal window over the app (dialogs, pickers, the tab switcher):
/// the surface color inside a `border`-colored outline.
pub fn modal(t: &Tokens, border: Color) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.surface)),
        border: box_border(t, border, 1.0),
        shadow: floating_shadow(t),
        ..container::Style::default()
    }
}

/// A banner across the top of a view (an operation in progress, a stash
/// to bring back): faintly filled with `color` and outlined in it.
pub fn banner(t: &Tokens, color: Color, amount: f32) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(tint(t.bg, color, amount))),
        border: control_border(t, color, 1.0),
        ..container::Style::default()
    }
}

/// The ring around the focused panel: `color` while focused, transparent
/// otherwise so the layout does not move.
pub fn focus_ring(t: &Tokens, color: Color) -> impl Fn(&Theme) -> container::Style + use<> {
    let border = if t.look.cards {
        let soft = if color.a > 0.0 {
            Color { a: 0.55, ..color }
        } else {
            color
        };
        box_border(t, soft, 1.0)
    } else {
        control_border(t, color, 1.0)
    };
    move |_| container::Style {
        border,
        ..container::Style::default()
    }
}

/// A ref badge drawn as a filled pill (modern look): `color` text on a faint
/// fill of it.
pub fn badge(t: &Tokens, color: Color) -> impl Fn(&Theme) -> container::Style + '_ {
    let amount = if t.dark { 0.20 } else { 0.13 };
    move |_| container::Style {
        text_color: Some(color),
        background: Some(Background::Color(tint(t.bg, color, amount))),
        border: control_border(t, Color::TRANSPARENT, 0.0),
        ..container::Style::default()
    }
}

/// The staged checkbox uses the same accent colors as the change list.
pub fn staged_checkbox(t: &Tokens) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style + '_ {
    move |_, status| {
        let color = match status {
            checkbox::Status::Active { is_checked: true } => t.added(),
            checkbox::Status::Hovered { .. } => t.accent(),
            checkbox::Status::Disabled { .. } => t.border,
            checkbox::Status::Active { is_checked: false } => t.dim,
        };
        checkbox::Style {
            background: Background::Color(t.bg),
            icon_color: color,
            border: Border {
                radius: t.look.control_radius.min(3.0).into(),
                ..square(color, 1.0)
            },
            text_color: None,
        }
    }
}

/// The window background.
pub fn app(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.bg)),
        ..container::Style::default()
    }
}

/// A bordered panel (sidebar, lists, command log): a square box in the
/// terminal look, a rounded card in the modern one.
pub fn panel(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.bg)),
        border: panel_border(t, t.border),
        ..container::Style::default()
    }
}

/// The side bar's panel: [`panel`] in the terminal look; in the modern one
/// a borderless card on the surface color.
pub fn side_panel(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(if t.look.cards {
            t.surface
        } else {
            t.bg
        })),
        border: if t.look.cards {
            box_border(t, Color::TRANSPARENT, 0.0)
        } else {
            square(t.border, 1.0)
        },
        ..container::Style::default()
    }
}

/// A panel's border: square in `color`, or a rounded card's quiet edge.
fn panel_border(t: &Tokens, color: Color) -> Border {
    if t.look.cards {
        box_border(t, t.border, 1.0)
    } else {
        square(color, 1.0)
    }
}

/// A panel with a colored border, for views that must be told apart at a
/// glance (local changes vs commit changes).
pub fn accent_panel(t: &Tokens, accent: Color) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.bg)),
        border: panel_border(t, tint(t.border, accent, 0.7)),
        ..container::Style::default()
    }
}

/// [`accent_panel`] floating over the app (the settings window): rounded
/// and shadowed as the look says.
pub fn floating_panel(t: &Tokens, accent: Color) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.bg)),
        border: box_border(t, tint(t.border, accent, 0.7), 1.0),
        shadow: floating_shadow(t),
        ..container::Style::default()
    }
}

/// Where a dragged branch or commit can be dropped: outlined while a drag
/// is on, filled once it is over it.
pub fn drop_target(t: &Tokens, over: bool) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        background: over.then(|| Background::Color(tint(t.bg, t.accent(), 0.25))),
        border: control_border(t, t.accent(), if over { 2.0 } else { 1.0 }),
        ..container::Style::default()
    }
}

/// Tab bar and status line.
pub fn bar(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.surface)),
        ..container::Style::default()
    }
}

/// The toolbar under the tab bar: faintly tinted with the accent of the
/// active tab above it, so it reads as that tab's toolbar and stands apart
/// from the tab strip.
pub fn toolbar(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    let amount = if t.dark { 0.10 } else { 0.12 };
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(tint(t.bg, t.accent(), amount))),
        ..container::Style::default()
    }
}

/// Tooltip box.
pub fn tooltip(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.surface)),
        border: box_border(t, if t.look.shadow { t.border } else { t.dim }, 1.0),
        shadow: floating_shadow(t),
        ..container::Style::default()
    }
}

/// Text button. In the terminal look (`[ Open ⌘O ]`) it is transparent
/// until hovered; in the modern look it rests faintly filled with `color`
/// and fills further on hover and press.
pub fn text_button(
    t: &Tokens,
    color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = if t.look.brackets {
            match status {
                button::Status::Hovered => Some(t.selection),
                button::Status::Pressed => Some(t.border),
                button::Status::Active | button::Status::Disabled => None,
            }
        } else {
            let fill = t.look.button_fill;
            match status {
                button::Status::Active => Some(tint(t.bg, color, fill)),
                button::Status::Hovered => Some(tint(t.bg, color, fill * 1.8)),
                button::Status::Pressed => Some(tint(t.bg, color, fill * 2.6)),
                button::Status::Disabled => None,
            }
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: if status == button::Status::Disabled {
                t.dim
            } else {
                color
            },
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A toolbar button: [`text_button`] in the terminal look; in the modern
/// one unfilled until hovered.
pub fn quiet_button(
    t: &Tokens,
    color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    let filled = text_button(t, color);
    move |theme, status| {
        let mut style = filled(theme, status);
        if !t.look.brackets && status == button::Status::Active {
            style.background = None;
        }
        style
    }
}

/// A one-glyph button (row actions such as stage `+`): transparent until
/// hovered in every look, so a list of them stays quiet.
pub fn glyph_button(
    t: &Tokens,
    color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = match status {
            button::Status::Hovered => Some(Background::Color(t.selection)),
            button::Status::Pressed => Some(Background::Color(t.border)),
            button::Status::Active | button::Status::Disabled => None,
        };
        button::Style {
            background,
            text_color: if status == button::Status::Disabled {
                t.dim
            } else {
                color
            },
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// An on/off toggle glyph: lit in the accent on the selection color while
/// on, dim until hovered while off.
pub fn mode_toggle(t: &Tokens, lit: bool) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let (background, text_color) = match (lit, status) {
            (true, _) => (Some(Background::Color(t.selection)), t.accent()),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Some(Background::Color(t.surface)), t.fg)
            }
            (false, _) => (None, t.dim),
        };
        button::Style {
            background,
            text_color,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A full-width list row: highlighted when selected or hovered.
pub fn row_button(
    t: &Tokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = match (selected, status) {
            (true, _) => Some(Background::Color(t.selection)),
            (false, button::Status::Hovered) => Some(Background::Color(t.surface)),
            (false, button::Status::Pressed) => Some(Background::Color(t.selection)),
            _ => None,
        };
        button::Style {
            background,
            text_color: t.fg,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A multi-line card in a list (worktrees). Only the selected one gets a
/// background: hovering leaves a card as it is, so a card under the
/// pointer never looks selected.
pub fn card_button(
    t: &Tokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = (selected || status == button::Status::Pressed)
            .then_some(Background::Color(t.selection));
        button::Style {
            background,
            text_color: t.fg,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A tab in the tab bar; the active one is drawn inverted like tmux in the
/// terminal look, and as a softly lit chip in the modern one.
pub fn tab(t: &Tokens, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) if !t.look.brackets => (
                Some(Background::Color(tint(t.surface, t.accent(), 0.22))),
                t.fg,
            ),
            (true, _) => (Some(Background::Color(t.accent())), t.bg),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Some(Background::Color(t.selection)), t.fg)
            }
            (false, _) => (None, t.dim),
        };
        button::Style {
            background,
            text_color,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A tab of the code view (LOCAL / COMMIT): filled with the view's accent
/// when active, accent-colored text otherwise.
pub fn code_tab(
    t: &Tokens,
    accent: Color,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) if t.look.cards => (Some(Background::Color(tint(t.bg, accent, 0.2))), t.fg),
            (true, _) => (Some(Background::Color(accent)), t.bg),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Some(Background::Color(tint(t.bg, accent, 0.25))), t.fg)
            }
            (false, _) => (None, tint(t.dim, accent, 0.5)),
        };
        button::Style {
            background,
            text_color,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// The `gf ❯` command line: no box, just text on the background.
pub fn prompt_input(t: &Tokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + '_ {
    move |_, _| text_input::Style {
        background: Background::Color(t.bg),
        border: control_border(t, Color::TRANSPARENT, 0.0),
        icon: t.dim,
        placeholder: t.dim,
        value: t.fg,
        selection: t.selection,
    }
}

/// Bordered single-line input used in dialogs and filters.
pub fn field_input(t: &Tokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + '_ {
    move |_, status| text_input::Style {
        background: Background::Color(t.bg),
        border: control_border(
            t,
            if matches!(status, text_input::Status::Focused { .. }) {
                t.accent()
            } else {
                t.border
            },
            1.0,
        ),
        icon: t.dim,
        placeholder: t.dim,
        value: t.fg,
        selection: t.selection,
    }
}

/// Bordered multi-line editor (commit details, dialog text areas).
pub fn text_area(t: &Tokens) -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style + '_ {
    move |_, status| text_editor::Style {
        background: Background::Color(t.bg),
        border: control_border(
            t,
            if matches!(status, text_editor::Status::Focused { .. }) {
                t.accent()
            } else {
                t.border
            },
            1.0,
        ),
        placeholder: t.dim,
        value: t.fg,
        selection: t.selection,
    }
}

/// `base` blended towards `over` by `amount` (0–1).
pub fn tint(base: Color, over: Color, amount: f32) -> Color {
    Color {
        r: base.r + (over.r - base.r) * amount,
        g: base.g + (over.g - base.g) * amount,
        b: base.b + (over.b - base.b) * amount,
        a: 1.0,
    }
}

/// Background of a diff line: faint green/red for added/removed lines, so
/// changes stay visible when the text itself is syntax-colored.
fn diff_line_bg(t: &Tokens, kind: LineKind) -> Option<Background> {
    let amount = if t.dark { 0.14 } else { 0.12 };
    match kind {
        LineKind::Context => None,
        LineKind::Added => Some(Background::Color(tint(t.bg, t.added(), amount))),
        LineKind::Removed => Some(Background::Color(tint(t.bg, t.removed(), amount))),
    }
}

/// A diff line's background color by change kind (`None`: unchanged).
pub fn diff_line_color(t: &Tokens, kind: LineKind) -> Option<Color> {
    match diff_line_bg(t, kind) {
        Some(Background::Color(c)) => Some(c),
        _ => None,
    }
}
