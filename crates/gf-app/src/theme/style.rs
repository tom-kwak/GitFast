//! Widget style functions built from [`Tokens`]. Corners, fills and
//! shadows follow the theme's [`Look`](super::Look): square, 1px borders and
//! no shadows in the terminal look, rounded and softly filled in the modern
//! one. Either way hover and pressed states stay clear so every clickable
//! thing visibly reacts (docs/DEVELOPMENT.md §4-3).

use super::contrast_ratio;
use gf_core::model::LineKind;
use iced::widget::{button, checkbox, container, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use super::Tokens;

/// A square outline.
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
        background: Some(Background::Color(floating_color(t))),
        border: box_border(t, frame_color(t, border), 1.0),
        shadow: floating_shadow(t),
        ..container::Style::default()
    }
}

/// Behind a floating box: a card's background where the window itself is
/// the surface color, so the box stands out from it.
fn floating_color(t: &Tokens) -> Color {
    if t.look.neutral_controls {
        t.bg
    } else {
        t.surface
    }
}

/// `color` for the outline of a box, or the quiet border in a neutral look.
fn frame_color(t: &Tokens, color: Color) -> Color {
    if t.look.neutral_controls {
        t.border
    } else {
        color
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
    let color = t.control(color);
    // As faint as the look likes, but never too faint to find (3:1).
    let opacity = (0..=20u8)
        .map(|step| t.look.focus_opacity + f32::from(step) * 0.05)
        .take_while(|&opacity| opacity < 1.0)
        .find(|&opacity| contrast_ratio(tint(t.window(), color, opacity), t.window()) >= 3.0)
        .unwrap_or(1.0);
    let color = Color {
        a: color.a * opacity,
        ..color
    };
    let border = panel_outline(t, color, 1.0);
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

/// The number of local changes on its [`segment_button`]. A solid fill rather than
/// the faint tint of [`badge`]: the tab under it may be gray, tinted yellow
/// or hovered. Where the selected tab is itself solid yellow, the number is
/// cut out of it instead.
pub fn change_count(t: &Tokens, selected: bool) -> impl Fn(&Theme) -> container::Style + '_ {
    let on_yellow = selected && !t.look.soft_tabs && !t.look.neutral_controls;
    let (fill, text) = if on_yellow {
        (t.bg, t.warning())
    } else {
        (t.change_count, if t.dark { t.bg } else { t.fg })
    };
    move |_| container::Style {
        text_color: Some(text),
        background: Some(Background::Color(fill)),
        border: control_border(t, Color::TRANSPARENT, 0.0),
        ..container::Style::default()
    }
}

/// The staged checkbox, drawn as [`check_box`] draws the others.
pub fn staged_checkbox(t: &Tokens) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style + '_ {
    move |_, status| {
        let color = match status {
            checkbox::Status::Active { is_checked: true } => t.accent(),
            checkbox::Status::Hovered { .. } => t.accent(),
            checkbox::Status::Disabled { .. } => t.border,
            checkbox::Status::Active { is_checked: false } => t.control_outline(),
        };
        let checked = matches!(
            status,
            checkbox::Status::Active { is_checked: true }
                | checkbox::Status::Hovered { is_checked: true }
        );
        // A neutral look fills the box, as desktop apps do.
        let (background, icon_color) = if t.look.neutral_controls && checked {
            (color, t.bg)
        } else {
            (t.bg, color)
        };
        checkbox::Style {
            background: Background::Color(background),
            icon_color,
            border: Border {
                radius: t.look.control_radius.min(3.0).into(),
                ..square(color, 1.0)
            },
            text_color: None,
        }
    }
}

/// The box of [`crate::widgets::check`].
pub fn check_box(t: &Tokens, checked: bool) -> impl Fn(&Theme) -> container::Style + '_ {
    let color = if checked {
        t.accent()
    } else {
        t.control_outline()
    };
    move |_| container::Style {
        background: Some(Background::Color(if checked { color } else { t.bg })),
        border: Border {
            radius: t.look.control_radius.min(3.0).into(),
            ..square(color, 1.0)
        },
        ..container::Style::default()
    }
}

/// The track a segmented control's choices sit in.
pub fn segment_track(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        background: Some(Background::Color(tint(t.bg, t.fg, 0.04))),
        border: control_border(t, t.border, 1.0),
        ..container::Style::default()
    }
}

/// A tab that switches a view: no fill until hovered, its words bright while
/// it is shown ([`crate::widgets::underlined`] draws the line).
pub fn view_tab(t: &Tokens, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: hovered.then(|| Background::Color(hover_color(t, t.selection))),
            text_color: if active || hovered { t.fg } else { t.dim },
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// The window background.
pub fn app(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(t.window())),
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
    move |_| {
        let (background, border) = if t.look.panel_radius.is_some() {
            (t.surface, panel_outline(t, Color::TRANSPARENT, 0.0))
        } else {
            (t.bg, panel_border(t, t.border))
        };
        container::Style {
            text_color: Some(t.fg),
            background: Some(Background::Color(background)),
            border,
            ..container::Style::default()
        }
    }
}

/// A panel's border: square in `color`, or a rounded card's quiet edge.
fn panel_border(t: &Tokens, color: Color) -> Border {
    let color = if t.look.panel_radius.is_some() {
        t.border
    } else {
        color
    };
    panel_outline(t, color, 1.0)
}

fn panel_outline(t: &Tokens, color: Color, width: f32) -> Border {
    Border {
        radius: t.look.panel_radius.unwrap_or_default().into(),
        ..square(color, width)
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
        border: box_border(t, frame_color(t, tint(t.border, accent, 0.7)), 1.0),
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

/// A strip inside a panel (the details of a commit, the header of a hunk):
/// [`bar`] with the corners of a control, so it sits in a rounded card.
pub fn inset(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |theme| container::Style {
        border: control_border(t, Color::TRANSPARENT, 0.0),
        ..bar(t)(theme)
    }
}

/// The toolbar under the tab bar: faintly tinted with the accent of the
/// active tab above it, so it reads as that tab's toolbar and stands apart
/// from the tab strip.
pub fn toolbar(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    let background = match (t.look.neutral_controls, t.dark) {
        (true, _) => t.surface,
        (false, true) => tint(t.bg, t.accent(), 0.10),
        (false, false) => tint(t.bg, t.accent(), 0.12),
    };
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(background)),
        ..container::Style::default()
    }
}

/// Tooltip box.
pub fn tooltip(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        text_color: Some(t.fg),
        background: Some(Background::Color(floating_color(t))),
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
    move |_, status| label_button(t, color, status, true)
}

/// A toolbar button: [`text_button`] in the terminal look; in the modern
/// one unfilled until hovered.
pub fn quiet_button(
    t: &Tokens,
    color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| label_button(t, color, status, false)
}

fn label_button(
    t: &Tokens,
    color: Color,
    status: button::Status,
    resting_fill: bool,
) -> button::Style {
    use button::Status::{Active, Disabled, Hovered, Pressed};

    let neutral = t.look.neutral_controls;
    let color = t.control(color);
    // Fainter there, so the pressed fill still leaves its label legible.
    let fill = t
        .look
        .button_fill
        .map(|amount| if neutral { amount * 0.75 } else { amount });
    let background = match (fill, status) {
        (Some(amount), Active) if resting_fill => Some(tint(t.bg, color, amount)),
        (Some(amount), Hovered) => Some(tint(t.bg, color, amount * 1.8)),
        (Some(amount), Pressed) => Some(tint(t.bg, color, amount * 2.6)),
        (None, Hovered) => Some(t.selection),
        (None, Pressed) => Some(t.border),
        (_, Active | Disabled) => None,
    };
    let text_color = if status == Disabled {
        t.dim
    } else if fill.is_some() && background.is_some() && (!t.dark || neutral) {
        // Keep the action hue legible against the stronger pressed tint.
        tint(color, t.fg, 0.35)
    } else {
        color
    };
    button::Style {
        background: background.map(Background::Color),
        text_color,
        border: control_border(t, Color::TRANSPARENT, 0.0),
        ..button::Style::default()
    }
}

/// The one button of a view that does what the view is for (Commit): solid
/// accent in a neutral look, [`text_button`] in the others.
pub fn primary_button(t: &Tokens) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        if !t.look.neutral_controls {
            return label_button(t, t.accent(), status, true);
        }
        let (background, text_color) = match status {
            button::Status::Active => (t.accent(), t.bg),
            button::Status::Hovered => (tint(t.accent(), t.fg, 0.12), t.bg),
            button::Status::Pressed => (tint(t.accent(), t.fg, 0.22), t.bg),
            button::Status::Disabled => (tint(t.bg, t.fg, 0.06), t.dim),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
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
            (true, _) if t.look.neutral_controls => (Some(Background::Color(t.selection)), t.fg),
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

/// The background of a row or tab under the pointer. In a neutral look it
/// shows both on the window surface and on a card, halfway to selected.
fn hover_color(t: &Tokens, resting: Color) -> Color {
    if t.look.neutral_controls {
        tint(t.window(), t.selection, 0.6)
    } else {
        resting
    }
}

/// What is behind a [`row_button`] in a side panel's list, and what it
/// turns to under the pointer: `(resting, hovered)`.
pub fn side_row_colors(t: &Tokens, selected: bool) -> (Color, Color) {
    let resting = if selected {
        t.selection
    } else if t.look.panel_radius.is_some() {
        t.surface
    } else {
        t.bg
    };
    (resting, hover_color(t, t.surface))
}

/// The same in a list that floats over the window ([`tooltip`]).
pub fn floating_row_colors(t: &Tokens, selected: bool) -> (Color, Color) {
    let resting = if selected {
        t.selection
    } else {
        floating_color(t)
    };
    (resting, hover_color(t, t.surface))
}

/// A full-width list row: highlighted when selected or hovered.
pub fn row_button(
    t: &Tokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = match (selected, status) {
            (true, _) => Some(Background::Color(t.selection)),
            (false, button::Status::Hovered) => Some(Background::Color(hover_color(t, t.surface))),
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
///
/// `mark`: a border (color, width) that calls for a look, as an AI agent
/// asking in the tree.
pub fn card_button(
    t: &Tokens,
    selected: bool,
    mark: Option<(Color, f32)>,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let background = (selected || status == button::Status::Pressed)
            .then_some(Background::Color(t.selection));
        let (color, width) = mark.unwrap_or((Color::TRANSPARENT, 0.0));
        let hovered = status == button::Status::Hovered;
        button::Style {
            background,
            // Its texts have colors of their own; the line that ties its
            // agents to it takes this one.
            text_color: tint(
                t.border,
                t.dim,
                if selected || hovered { 0.7 } else { 0.25 },
            ),
            border: control_border(t, color, width),
            ..button::Style::default()
        }
    }
}

/// The colors of a row inside a [`card_button`]: `(resting, hovered)`. It
/// has to show on the card's own fill, too.
pub fn nested_row_colors(t: &Tokens, card_selected: bool, picked: bool) -> (Color, Color) {
    let (card, _) = side_row_colors(t, card_selected);
    let picked_fill = tint(card, t.fg, 0.1);
    if picked {
        (picked_fill, picked_fill)
    } else {
        (card, tint(card, t.fg, 0.06))
    }
}

/// A row inside a [`card_button`] with an action of its own.
pub fn nested_row(
    t: &Tokens,
    card_selected: bool,
    picked: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    let (resting, hovered) = nested_row_colors(t, card_selected, picked);
    move |_, status| {
        let fill = match status {
            button::Status::Hovered | button::Status::Pressed => Some(hovered),
            button::Status::Active | button::Status::Disabled => picked.then_some(resting),
        };
        button::Style {
            background: fill.map(Background::Color),
            text_color: t.fg,
            border: control_border(t, Color::TRANSPARENT, 0.0),
            ..button::Style::default()
        }
    }
}

/// A button filled with `fill` whatever the pointer does: its mark alone
/// lights up.
pub fn filled(t: &Tokens, fill: Color) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, _| button::Style {
        background: Some(Background::Color(fill)),
        text_color: t.fg,
        border: control_border(t, Color::TRANSPARENT, 0.0),
        ..button::Style::default()
    }
}

/// A tab in the tab bar; the active one is drawn inverted like tmux in the
/// terminal look, and as a softly lit chip in the modern one.
pub fn tab(t: &Tokens, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) if t.look.neutral_controls => (Some(Background::Color(t.selection)), t.fg),
            (true, _) if t.look.soft_tabs => (
                Some(Background::Color(tint(t.surface, t.accent(), 0.22))),
                t.fg,
            ),
            (true, _) => (Some(Background::Color(t.accent())), t.bg),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Some(Background::Color(hover_color(t, t.selection))), t.fg)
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

/// A button inside a [`tab`] (its `×`, its `▾`): no fill of its own until the
/// pointer is on it or what it opens is `open`, then a fill that shows on the
/// tab around it.
pub fn tab_part(
    t: &Tokens,
    active: bool,
    open: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    let around = tab(t, active);
    move |theme, status| {
        let amount = match status {
            button::Status::Hovered => 0.15,
            button::Status::Pressed => 0.25,
            button::Status::Active | button::Status::Disabled if open => 0.15,
            button::Status::Active | button::Status::Disabled => {
                return button::Style {
                    background: None,
                    ..around(theme, status)
                };
            }
        };
        // The pointer is on the tab too, so it is drawn hovered.
        let mut style = around(theme, button::Status::Hovered);
        if let Some(Background::Color(under)) = style.background {
            style.background = Some(Background::Color(tint(under, style.text_color, amount)));
        }
        style
    }
}

/// A tab of the code view (LOCAL / COMMIT): filled with the view's accent
/// when active, accent-colored text otherwise.
pub fn segment_button(
    t: &Tokens,
    accent: Color,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) if t.look.neutral_controls => (Some(Background::Color(t.selection)), t.fg),
            (false, button::Status::Active | button::Status::Disabled)
                if t.look.neutral_controls =>
            {
                (None, t.dim)
            }
            (false, _) if t.look.neutral_controls => {
                (Some(Background::Color(hover_color(t, t.selection))), t.fg)
            }
            (true, _) if t.look.soft_tabs => {
                (Some(Background::Color(tint(t.bg, accent, 0.2))), t.fg)
            }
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
                t.control_outline()
            },
            1.0,
        ),
        icon: t.dim,
        placeholder: t.dim,
        value: t.fg,
        selection: t.selection,
    }
}

/// A field that cannot be filled in just now and says why: the outline of
/// one, on the dialog's own background.
pub fn fixed_field(t: &Tokens) -> impl Fn(&Theme) -> container::Style + '_ {
    move |_| container::Style {
        border: control_border(t, t.border, 1.0),
        ..container::Style::default()
    }
}

/// A field to write in that is still closed: a button until it is pressed.
pub fn closed_field(t: &Tokens) -> impl Fn(&Theme, button::Status) -> button::Style + '_ {
    move |_, status| {
        let lit = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(t.bg)),
            text_color: t.dim,
            border: control_border(t, if lit { t.dim } else { t.control_outline() }, 1.0),
            ..button::Style::default()
        }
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
                t.control_outline()
            },
            1.0,
        ),
        placeholder: t.dim,
        value: t.fg,
        selection: t.selection,
    }
}

/// A thin rule between two groups on a bar, or two groups of a menu.
pub fn rule(t: &Tokens) -> impl Fn(&Theme) -> container::Style + use<> {
    let color = tint(t.border, t.dim, 0.25);
    move |_| container::Style::default().background(color)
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

fn diff_tint(t: &Tokens, kind: LineKind, amount: f32) -> Option<Color> {
    match kind {
        LineKind::Context => None,
        LineKind::Added => Some(tint(t.bg, t.added(), amount)),
        LineKind::Removed => Some(tint(t.bg, t.removed(), amount)),
    }
}

/// A diff line's background color by change kind (`None`: unchanged).
pub fn diff_line_color(t: &Tokens, kind: LineKind) -> Option<Color> {
    diff_tint(t, kind, if t.dark { 0.14 } else { 0.12 })
}

/// Stronger fill for the changed text within a replaced line.
pub fn diff_block_color(t: &Tokens, kind: LineKind) -> Option<Color> {
    diff_tint(t, kind, if t.dark { 0.30 } else { 0.25 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, preset};

    #[test]
    fn the_change_count_stands_out_on_its_tab_in_every_theme() {
        use button::Status::{Active, Hovered, Pressed};

        for name in [
            "dark",
            "light",
            "modern-dark",
            "modern-light",
            "studio-dark",
            "studio-light",
        ] {
            let t = preset(name);
            let theme = t.iced_theme();
            for selected in [false, true] {
                let count = change_count(&t, selected)(&theme);
                let (Some(text), Some(Background::Color(fill))) =
                    (count.text_color, count.background)
                else {
                    panic!("{name}: the count has no color or fill");
                };
                let ratio = contrast_ratio(text, fill);
                assert!(ratio >= 4.5, "{name} selected={selected}: {ratio:.2}");
                for status in [Active, Hovered, Pressed] {
                    let tab = segment_button(&t, t.warning(), selected)(&theme, status);
                    let under = match tab.background {
                        Some(Background::Color(color)) => color,
                        _ => t.window(),
                    };
                    // The number carries the meaning; its fill has to show.
                    let ratio = contrast_ratio(fill, under);
                    assert!(
                        ratio >= 1.3,
                        "{name} selected={selected} {status:?}: {ratio:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn filled_button_labels_contrast_with_their_fill() {
        use button::Status::{Active, Hovered, Pressed};

        for name in ["modern-light", "studio-light", "studio-dark"] {
            let t = preset(name);
            let theme = t.iced_theme();
            for color in [t.accent(), t.error(), t.dim] {
                let normal = text_button(&t, color);
                let quiet = quiet_button(&t, color);
                assert!(quiet(&theme, Active).background.is_none());
                for (style, status) in [
                    (normal(&theme, Active), Active),
                    (normal(&theme, Hovered), Hovered),
                    (normal(&theme, Pressed), Pressed),
                    (quiet(&theme, Hovered), Hovered),
                    (quiet(&theme, Pressed), Pressed),
                ] {
                    let Some(Background::Color(bg)) = style.background else {
                        panic!("missing fill for {status:?}");
                    };
                    let ratio = contrast_ratio(style.text_color, bg);
                    assert!(ratio >= 4.5, "{name} {color:?} {status:?}: {ratio:.2}");
                }
            }
            for status in [Active, Hovered, Pressed] {
                let style = primary_button(&t)(&theme, status);
                let Some(Background::Color(bg)) = style.background else {
                    panic!("missing fill for {status:?}");
                };
                let ratio = contrast_ratio(style.text_color, bg);
                assert!(ratio >= 4.5, "{name} primary {status:?}: {ratio:.2}");
            }
        }
    }
}
