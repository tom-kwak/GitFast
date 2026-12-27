//! The product mark of each AI agent gf follows, drawn before its name so
//! the agent reads at a glance (docs/AI_INTEGRATION.md §4).
//!
//! The marks are Simple Icons' (CC0) and Lobe Icons' (MIT; the trademarks
//! are their owners', see `assets/agents/NOTICE.md`) in the brands' own colors: an
//! exception to "colors come from `Tokens`", since a recolored mark is no
//! longer the brand's. OpenAI's, GitHub Copilot's and Antigravity's marks are
//! black, which the brands give in white on dark backgrounds, so those come
//! in both.

use std::sync::LazyLock;

use iced::widget::svg::{self, Svg};
use iced::{ContentFit, Length};

use crate::theme::Tokens;

/// One mark: its provider's key, its SVG, and its colors on a light and on
/// a dark background.
struct Mark {
    key: &'static str,
    svg: &'static str,
    light: &'static str,
    dark: &'static str,
}

const MARKS: [Mark; 4] = [
    Mark {
        key: "claude",
        svg: include_str!("../../assets/agents/claude.svg"),
        light: "#D97757",
        dark: "#D97757",
    },
    Mark {
        key: "codex",
        svg: include_str!("../../assets/agents/codex.svg"),
        light: "#000000",
        dark: "#FFFFFF",
    },
    Mark {
        key: "copilot",
        svg: include_str!("../../assets/agents/copilot.svg"),
        light: "#000000",
        dark: "#FFFFFF",
    },
    Mark {
        key: "antigravity",
        svg: include_str!("../../assets/agents/antigravity.svg"),
        light: "#000000",
        dark: "#FFFFFF",
    },
];

/// Handles made once: a handle's id is a hash of its bytes, so making one
/// per frame would hash the SVG every frame.
struct Handles {
    key: &'static str,
    light: svg::Handle,
    dark: svg::Handle,
}

static HANDLES: LazyLock<Vec<Handles>> = LazyLock::new(|| {
    MARKS
        .iter()
        .map(|m| Handles {
            key: m.key,
            light: svg::Handle::from_memory(colored(m.svg, m.light).into_bytes()),
            dark: svg::Handle::from_memory(colored(m.svg, m.dark).into_bytes()),
        })
        .collect()
});

/// `svg` with `fill` on its root: Simple Icons' files carry no color.
fn colored(svg: &str, fill: &str) -> String {
    svg.replacen("<svg ", &format!("<svg fill=\"{fill}\" "), 1)
}

/// Whether gf has a mark for the provider with this key.
pub fn has(key: &str) -> bool {
    MARKS.iter().any(|m| m.key == key)
}

/// The mark of the provider with this key, as tall as a line of text;
/// `None` for one without a mark (a provider gf no longer follows).
pub fn agent_logo<'a>(t: &Tokens, key: &str) -> Option<Svg<'a>> {
    let handles = HANDLES.iter().find(|h| h.key == key)?;
    let handle = if t.dark {
        &handles.dark
    } else {
        &handles.light
    };
    let size = t.font_size;
    Some(
        Svg::new(handle.clone())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .content_fit(ContentFit::Contain),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_followed_agent_has_a_mark() {
        for p in gf_agent::provider::ALL {
            assert!(has(p.key), "{}", p.key);
        }
        for p in gf_agent::provider::LEGACY {
            assert!(!has(p.key), "{}", p.key);
        }
    }

    #[test]
    fn a_mark_is_colored_on_its_root() {
        for m in &MARKS {
            assert!(m.svg.starts_with("<svg "), "{}", m.key);
            assert!(!m.svg.contains("fill="), "{}", m.key);
            let svg = colored(m.svg, m.dark);
            assert!(svg.starts_with(&format!("<svg fill=\"{}\" ", m.dark)));
            assert_eq!(svg.matches("fill=").count(), 1, "{}", m.key);
        }
    }
}
