//! Built-in themes pair a palette with a [`Look`](super::Look).
//! Register a theme in [`PRESETS`] and [`CHOICES`]. A dark/light pair can
//! follow the system mode through [`FOLLOW_SYSTEM`]. The names are shared
//! by the settings file and `:theme <name>`.

mod modern;
mod palettes;

use gf_config::canonical_theme_name;
use iced::Color;

use super::{Look, Tokens};

/// The theme setting that follows the system's light or dark mode with the
/// default palettes.
pub const SYSTEM: &str = "system";

/// Theme settings that follow the system mode: `(name, dark, light)`.
const FOLLOW_SYSTEM: &[(&str, &str, &str)] = &[
    (SYSTEM, "dark", "light"),
    ("modern", "modern-dark", "modern-light"),
];

/// A named pairing of colors and widget styling.
struct Preset {
    name: &'static str,
    look: Look,
    build: fn(&'static str, Look) -> Tokens,
}

/// Every built-in theme. The first one is the fallback for unknown names.
const PRESETS: &[Preset] = &[
    Preset {
        name: "dark",
        look: Look::TERMINAL,
        build: palettes::warm_dark,
    },
    Preset {
        name: "light",
        look: Look::TERMINAL,
        build: palettes::warm_light,
    },
    Preset {
        name: "modern-dark",
        look: Look::MODERN,
        build: modern::modern_dark,
    },
    Preset {
        name: "modern-light",
        look: Look::MODERN,
        build: modern::modern_light,
    },
    Preset {
        name: "dracula",
        look: Look::TERMINAL,
        build: palettes::dracula,
    },
];

/// What the theme setting can be: the system followers, then each preset
/// in [`PRESETS`] order. Settings lists them in this order and `:theme`
/// cycles through them.
pub const CHOICES: &[&str] = &[
    SYSTEM,
    "modern",
    "dark",
    "light",
    "modern-dark",
    "modern-light",
    "dracula",
];

/// The selectable name for a command argument, including old aliases.
pub fn choice(name: &str) -> Option<&'static str> {
    let name = canonical_theme_name(name);
    CHOICES.iter().copied().find(|&choice| choice == name)
}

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
        None => canonical_theme_name(name),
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

/// Looks up a preset by name or alias; unknown names fall back to `dark`.
pub fn preset(name: &str) -> Tokens {
    let name = canonical_theme_name(name);
    let found = PRESETS
        .iter()
        .find(|p| p.name == name)
        .unwrap_or(&PRESETS[0]);
    (found.build)(found.name, found.look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast_ratio;

    /// Every preset name in the order of [`PRESETS`].
    fn preset_names() -> Vec<&'static str> {
        PRESETS.iter().map(|p| p.name).collect()
    }

    #[test]
    fn every_listed_preset_resolves_to_itself() {
        for name in preset_names() {
            assert_eq!(preset(name).name, name);
        }
        assert_eq!(preset("nope").name, "dark");
    }

    #[test]
    fn old_names_choose_the_new_presets_without_appearing_in_the_list() {
        for (names, current) in [
            (["gf-dark", "cd-dark", "claude-dark"], "dark"),
            (["gf-light", "cd-light", "claude-light"], "light"),
        ] {
            for old in names {
                assert_eq!(choice(old), Some(current));
                assert_eq!(preset(old), preset(current));
                assert!(!CHOICES.contains(&old));
            }
        }
        assert_eq!(choice("nope"), None);
    }

    #[test]
    fn system_draws_the_default_theme_of_the_system_mode() {
        assert_eq!(resolve(SYSTEM, true), "dark");
        assert_eq!(resolve(SYSTEM, false), "light");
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
        assert_eq!(preset("dark").look, Look::TERMINAL);
        assert_eq!(preset("light").look, Look::TERMINAL);
        assert_eq!(preset("dracula").look, Look::TERMINAL);
        assert_eq!(preset("modern-dark").look, Look::MODERN);
        assert_eq!(preset("modern-light").look, Look::MODERN);
    }

    #[test]
    fn modern_presets_use_neutral_backgrounds_and_indigo_accents() {
        for (name, bg, accent) in [
            ("modern-dark", 0x16171b, 0x8b95ff),
            ("modern-light", 0xffffff, 0x5b5bd6),
        ] {
            let t = preset(name);
            assert_eq!((t.bg, t.accent()), (rgb(bg), rgb(accent)), "{name}");
        }
    }

    #[test]
    fn diff_selection_text_contrasts_with_its_background_in_every_theme() {
        for name in preset_names() {
            let (bg, fg) = preset(name).diff_selection;
            assert!(contrast_ratio(bg, fg) >= 4.5, "{name}");
        }
    }

    #[test]
    fn secondary_and_added_text_contrast_on_base_surfaces() {
        for name in preset_names() {
            let t = preset(name);
            for (label, color) in [("secondary", t.dim), ("added", t.added())] {
                for (surface, background) in [("window", t.bg), ("panel", t.surface)] {
                    let ratio = contrast_ratio(color, background);
                    assert!(ratio >= 4.5, "{name}: {label} on {surface}: {ratio:.2}");
                }
            }
        }
    }
}
