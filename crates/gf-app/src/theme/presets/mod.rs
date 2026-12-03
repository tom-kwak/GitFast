//! Built-in themes. A theme is a color scheme plus a [`Look`](super::Look):
//! the terminal-look schemes are in [`terminal`], the modern-look ones in
//! [`modern`]. Add a theme by writing its function in the module of its look
//! and adding a row to [`PRESETS`] (and [`CHOICES`]); a dark/light pair can
//! also get a name that follows the system mode in [`FOLLOW_SYSTEM`]. Names
//! are what the settings file and `:theme <name>` use.

mod modern;
mod terminal;

use iced::Color;

use super::Tokens;

/// The theme setting that follows the system's light or dark mode with the
/// gf themes.
pub const SYSTEM: &str = "system";

/// Theme settings that follow the system mode: `(name, dark, light)`.
const FOLLOW_SYSTEM: &[(&str, &str, &str)] = &[
    (SYSTEM, "gf-dark", "gf-light"),
    ("modern", "modern-dark", "modern-light"),
];

/// A built-in theme: its name, other names it is still found by, and the
/// function that builds it.
struct Preset {
    name: &'static str,
    aliases: &'static [&'static str],
    build: fn() -> Tokens,
}

/// Every built-in theme. The first one is the fallback for unknown names.
const PRESETS: &[Preset] = &[
    Preset {
        name: "gf-dark",
        aliases: &[],
        build: terminal::gf_dark,
    },
    Preset {
        name: "gf-light",
        aliases: &[],
        build: terminal::gf_light,
    },
    Preset {
        name: "modern-dark",
        aliases: &[],
        build: modern::modern_dark,
    },
    Preset {
        name: "modern-light",
        aliases: &[],
        build: modern::modern_light,
    },
    Preset {
        name: "dracula",
        aliases: &[],
        build: terminal::dracula,
    },
    Preset {
        name: "cd-dark",
        aliases: &["claude-dark"],
        build: terminal::claude_dark,
    },
    Preset {
        name: "cd-light",
        aliases: &["claude-light"],
        build: terminal::claude_light,
    },
];

/// What the theme setting can be: the system followers, then each preset
/// in [`PRESETS`] order. Settings lists them in this order and `:theme`
/// cycles through them.
pub const CHOICES: &[&str] = &[
    SYSTEM,
    "modern",
    "gf-dark",
    "gf-light",
    "modern-dark",
    "modern-light",
    "dracula",
    "cd-dark",
    "cd-light",
];

/// Whether the theme setting `name` changes with the system's light or dark
/// mode.
pub fn follows_system(name: &str) -> bool {
    FOLLOW_SYSTEM.iter().any(|f| f.0 == name)
}

/// The preset a theme setting draws with: a system follower is its dark or
/// light preset as the system is dark or light.
pub fn resolve(name: &str, system_dark: bool) -> &str {
    match FOLLOW_SYSTEM.iter().find(|f| f.0 == name) {
        Some((_, dark, _)) if system_dark => dark,
        Some((_, _, light)) => light,
        None => name,
    }
}

const DEFAULT_FONT_SIZE: f32 = 13.0;

const fn rgb(hex: u32) -> Color {
    Color::from_rgb8(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

/// Looks up a preset by name or alias; unknown names fall back to `gf-dark`.
pub fn preset(name: &str) -> Tokens {
    let found = PRESETS
        .iter()
        .find(|p| p.name == name || p.aliases.contains(&name))
        .unwrap_or(&PRESETS[0]);
    (found.build)()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Look;

    /// Every preset name in the order of [`PRESETS`].
    fn preset_names() -> Vec<&'static str> {
        PRESETS.iter().map(|p| p.name).collect()
    }

    #[test]
    fn every_listed_preset_resolves_to_itself() {
        for name in preset_names() {
            assert_eq!(preset(name).name, name);
        }
        assert_eq!(preset("claude-dark").name, "cd-dark");
        assert_eq!(preset("claude-light").name, "cd-light");
        assert_eq!(preset("nope").name, "gf-dark");
    }

    #[test]
    fn system_draws_the_gf_theme_of_the_system_mode() {
        assert_eq!(resolve(SYSTEM, true), "gf-dark");
        assert_eq!(resolve(SYSTEM, false), "gf-light");
        assert_eq!(resolve("modern", true), "modern-dark");
        assert_eq!(resolve("modern", false), "modern-light");
        assert_eq!(resolve("dracula", false), "dracula");
        assert!(follows_system(SYSTEM) && follows_system("modern"));
        assert!(!follows_system("modern-dark"));
    }

    #[test]
    fn choices_are_the_followers_then_every_preset() {
        let followers: Vec<&str> = FOLLOW_SYSTEM.iter().map(|f| f.0).collect();
        assert_eq!(CHOICES[..followers.len()], followers[..]);
        assert_eq!(CHOICES[followers.len()..], preset_names()[..]);
        for (_, dark, light) in FOLLOW_SYSTEM {
            assert_eq!(preset(dark).name, *dark);
            assert_eq!(preset(light).name, *light);
            assert!(preset(dark).dark && !preset(light).dark);
        }
    }

    #[test]
    fn each_theme_carries_the_look_of_its_family() {
        assert_eq!(preset("gf-dark").look, Look::TERMINAL);
        assert_eq!(preset("dracula").look, Look::TERMINAL);
        assert_eq!(preset("modern-dark").look, Look::MODERN);
        assert_eq!(preset("modern-light").look, Look::MODERN);
    }

    #[test]
    fn diff_selection_text_contrasts_with_its_background_in_every_theme() {
        fn luminance(c: Color) -> f32 {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        }

        for name in preset_names() {
            let (bg, fg) = preset(name).diff_selection;
            let (bg, fg) = (luminance(bg), luminance(fg));
            assert!((bg.max(fg) + 0.05) / (bg.min(fg) + 0.05) >= 4.5, "{name}");
        }
    }
}
