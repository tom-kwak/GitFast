//! What the tokens of a request cost at the list prices of the APIs, as
//! published on 2027-01-01:
//!
//! - <https://platform.claude.com/docs/en/about-claude/pricing>
//! - <https://developers.openai.com/api/docs/pricing> (Standard tier)
//!
//! A model that is not here has no price: the session's cost is then left
//! out, not guessed.

/// Tokens of one request, each counted once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Tokens {
    /// Input neither read from the cache nor written to it.
    pub fresh: u64,
    pub cache_read: u64,
    /// Written to the cache that is kept the shorter time, and the longer.
    pub cache_write: u64,
    pub cache_write_long: u64,
    pub output: u64,
}

impl Tokens {
    pub fn input(&self) -> u64 {
        self.fresh + self.cache_read + self.cache_write + self.cache_write_long
    }

    pub fn total(&self) -> u64 {
        self.input() + self.output
    }
}

/// Nano-dollars a token; the same number as dollars per billion tokens.
struct Price {
    input: u64,
    cache_read: u64,
    output: u64,
}

/// Dollars per million tokens, in thousandths.
const fn price(input: u64, cache_read: u64, output: u64) -> Price {
    Price {
        input,
        cache_read,
        output,
    }
}

/// Input above which OpenAI bills the whole request at the long rates: twice
/// the input's and one and a half times the output's.
const OPENAI_LONG: u64 = 272_000;
/// The same for Claude Haiku 5.5, where all rates are five times as high.
const HAIKU_LONG: u64 = 100_000;

/// What a request to `model` cost, in nano-dollars. `None`: no price known.
pub(super) fn cost(model: &str, tokens: &Tokens) -> Option<u64> {
    let model = undated(model);
    let claude = model.starts_with("claude-");
    let p = if claude {
        claude_price(model)?
    } else {
        openai_price(model)?
    };
    // Both bill a cache write at 1.25 times the input, and at twice it when
    // it is kept longer.
    let input = tokens.fresh * p.input
        + tokens.cache_read * p.cache_read
        + tokens.cache_write * p.input * 5 / 4
        + tokens.cache_write_long * p.input * 2;
    let output = tokens.output * p.output;
    Some(if claude {
        let long = model == "claude-haiku-5-5" && tokens.input() > HAIKU_LONG;
        (input + output) * if long { 5 } else { 1 }
    } else if tokens.input() > OPENAI_LONG && has_long_rates(model) {
        input * 2 + output * 3 / 2
    } else {
        input + output
    })
}

/// `claude-haiku-4-5-20251001` without its date.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => model,
    }
}

fn claude_price(model: &str) -> Option<Price> {
    Some(match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => price(8_000, 200, 40_000),
        "claude-fable-5-1" | "claude-mythos-5-1" => price(10_000, 250, 50_000),
        "claude-fable-5" | "claude-mythos-5" => price(10_000, 1_000, 50_000),
        "claude-opus-5-6" | "claude-opus-5-5" => price(4_000, 200, 20_000),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6"
        | "claude-opus-4-5" => price(5_000, 500, 25_000),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => price(2_000, 100, 10_000),
        "claude-sonnet-5" => price(2_000, 200, 10_000),
        "claude-sonnet-4-6" | "claude-sonnet-4-5" => price(3_000, 300, 15_000),
        "claude-haiku-5-5" => price(100, 10, 500),
        "claude-haiku-4-5" => price(1_000, 100, 5_000),
        _ => return None,
    })
}

fn openai_price(model: &str) -> Option<Price> {
    Some(match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => price(8_000, 400, 40_000),
        "gpt-6-astra" => price(10_000, 1_000, 50_000),
        "gpt-6.2-sol" | "gpt-6.1-sol" => price(2_000, 100, 10_000),
        "gpt-6-sol" => price(2_000, 200, 10_000),
        "gpt-6.1-terra" => price(1_000, 50, 5_000),
        "gpt-6-luna" => price(100, 10, 500),
        "gpt-5.6-sol" => price(5_000, 500, 30_000),
        "gpt-5.6-terra" => price(2_000, 200, 12_000),
        "gpt-5.6-luna" => price(200, 20, 1_200),
        "gpt-5.5" => price(5_000, 500, 30_000),
        "gpt-5.4" => price(2_500, 250, 15_000),
        "gpt-5.4-mini" => price(750, 75, 4_500),
        "gpt-5.3-codex" | "gpt-5.2" => price(1_750, 175, 14_000),
        "gpt-5.1" => price(1_250, 125, 10_000),
        _ => return None,
    })
}

fn has_long_rates(model: &str) -> bool {
    !matches!(
        model,
        "gpt-5.4-mini" | "gpt-5.3-codex" | "gpt-5.2" | "gpt-5.1"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLION: u64 = 1_000_000;
    const DOLLAR: u64 = 1_000_000_000;

    #[test]
    fn each_kind_of_token_has_its_price() {
        let opus = |tokens| cost("claude-opus-5-6", &tokens);
        let none = Tokens::default;
        let fresh = MILLION;
        assert_eq!(opus(Tokens { fresh, ..none() }), Some(4 * DOLLAR));
        let cache_read = MILLION;
        assert_eq!(
            opus(Tokens {
                cache_read,
                ..none()
            }),
            Some(DOLLAR / 5)
        );
        let cache_write = MILLION;
        assert_eq!(
            opus(Tokens {
                cache_write,
                ..none()
            }),
            Some(5 * DOLLAR)
        );
        let cache_write_long = MILLION;
        assert_eq!(
            opus(Tokens {
                cache_write_long,
                ..none()
            }),
            Some(8 * DOLLAR)
        );
        let output = MILLION;
        assert_eq!(opus(Tokens { output, ..none() }), Some(20 * DOLLAR));
    }

    #[test]
    fn a_long_request_costs_more_where_the_vendor_says_so() {
        let of = |fresh| Tokens {
            fresh,
            output: 1_000,
            ..Tokens::default()
        };
        let luna = |fresh| cost("gpt-6-luna", &of(fresh));
        assert_eq!(luna(272_000), Some(272_000 * 100 + 1_000 * 500));
        assert_eq!(luna(272_001), Some(272_001 * 200 + 1_000 * 750));
        let haiku = |fresh| cost("claude-haiku-5-5", &of(fresh));
        assert_eq!(haiku(100_000), Some(100_000 * 100 + 1_000 * 500));
        assert_eq!(haiku(100_001), Some(100_001 * 500 + 1_000 * 2_500));
    }

    #[test]
    fn a_model_is_known_by_its_whole_name() {
        let one = Tokens {
            output: 1,
            ..Tokens::default()
        };
        assert_eq!(cost("claude-haiku-4-5-20251001", &one), Some(5_000));
        assert_eq!(cost("claude-opus-5-9", &one), None);
        assert_eq!(cost("gpt-7", &one), None);
    }
}
