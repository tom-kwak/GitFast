//! How much of a plan's limits is used, as the agents tell it. They give the
//! share that is used, not a number of tokens.
//!
//! Two ways lead here. While an agent is in use, what it writes or hands out
//! anyway is read: Codex's file of the conversation ([`crate::usage`]), and
//! what Claude Code and Antigravity CLI give their status line
//! ([`crate::status_line`]). Once that is old, the agent's program is asked
//! ([`question`]) beside its conversations, which costs no tokens.
//!
//! What does not read as expected is left out.

use std::ffi::OsString;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::usage::unix_ms;

/// A limit on what is used within a span of time.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The span: `5h`, `7d`.
    pub name: String,
    /// The models it counts, where there is one for each group of them.
    pub of: Option<String>,
    /// Percent used; can be past 100.
    pub used: f64,
    /// When it starts over (Unix seconds).
    pub resets: Option<u64>,
}

/// The limits of one agent's account.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// At least one.
    pub windows: Vec<Window>,
    /// When the agent told (Unix seconds).
    pub at: u64,
}

impl Limits {
    fn new(windows: Vec<Window>, at: u64) -> Option<Self> {
        (!windows.is_empty()).then_some(Self { windows, at })
    }

    /// The windows that did not start over since: what was used in the others
    /// is not known.
    pub fn current(&self, now: u64) -> impl Iterator<Item = &Window> {
        self.windows
            .iter()
            .filter(move |w| w.resets.is_none_or(|at| at > now))
    }

    /// The one to show where there is room for one: of the shortest span,
    /// and of several such the one closest to its end.
    pub fn nearest(&self, now: u64) -> Option<&Window> {
        self.current(now).min_by(|a, b| {
            let spans = minutes(&a.name).cmp(&minutes(&b.name));
            spans.then_with(|| b.used.total_cmp(&a.used))
        })
    }
}

/// What a session tells of how it is paid for.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// From a plan, with these limits.
    Limits(Limits),
    /// It was answered and has no limits: with an API key, each token is
    /// paid for.
    ByUse,
}

/// Of what `agent` gives its status line, the part with its limits and the
/// session: all that gf is sent. `None` when it does not tell yet.
pub fn told_part(agent: &str, payload: &[u8]) -> Option<Vec<u8>> {
    let key = match agent {
        "claude" => "rate_limits",
        "antigravity" => "quota",
        _ => return None,
    };
    let payload: Value = serde_json::from_slice(payload).ok()?;
    let part = payload.get(key).filter(|part| part.is_object());
    // Claude Code has no limits before the first answer either.
    let answered = agent == "claude"
        && payload
            .pointer("/context_window/total_input_tokens")
            .and_then(Value::as_u64)
            .is_some_and(|tokens| tokens > 0);
    if part.is_none() && !answered {
        return None;
    }
    let session = payload.get("session_id");
    serde_json::to_vec(&json!({ key: part, "session_id": session, "answered": answered })).ok()
}

/// Reads what [`told_part`] left, told at `at`, with the session.
pub fn told(agent: &str, part: &[u8], at: u64) -> Option<(Option<String>, Told)> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Part {
        rate_limits: Option<ClaudeWindows>,
        quota: Option<serde_json::Map<String, Value>>,
        session_id: Option<String>,
        answered: bool,
    }
    let part: Part = serde_json::from_slice(part).ok()?;
    let windows = match agent {
        "claude" => part.rate_limits.unwrap_or_default().read(),
        "antigravity" => part
            .quota
            .iter()
            .flatten()
            .filter_map(|(id, bucket)| antigravity_window(id, bucket))
            .collect(),
        _ => return None,
    };
    let told = match Limits::new(windows, at) {
        Some(limits) => Told::Limits(limits),
        None if part.answered => Told::ByUse,
        None => return None,
    };
    Some((part.session_id, told))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeWindows {
    five_hour: Option<ClaudeWindow>,
    seven_day: Option<ClaudeWindow>,
}

#[derive(Deserialize)]
struct ClaudeWindow {
    /// So in the status line, and `utilization` in its settings file.
    #[serde(alias = "utilization")]
    used_percentage: Option<f64>,
    resets_at: Option<Value>,
}

impl ClaudeWindows {
    fn read(self) -> Vec<Window> {
        [("5h", self.five_hour), ("7d", self.seven_day)]
            .into_iter()
            .filter_map(|(name, window)| {
                let window = window?;
                Some(Window {
                    name: name.to_owned(),
                    of: None,
                    used: window.used_percentage?,
                    resets: window.resets_at.as_ref().and_then(seconds),
                })
            })
            .collect()
    }
}

/// A time as Unix seconds, or as text in UTC.
fn seconds(time: &Value) -> Option<u64> {
    let Some(text) = time.as_str() else {
        return time.as_u64();
    };
    let utc = text.strip_suffix("+00:00").map(|t| format!("{t}Z"));
    Some(unix_ms(utc.as_deref().unwrap_or(text))? / 1000)
}

/// `id` is the group of models and the span: `gemini-weekly`.
fn antigravity_window(id: &str, bucket: &Value) -> Option<Window> {
    if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let left = bucket.get("remaining_fraction")?.as_f64()?;
    let (of, span) = id.rsplit_once('-').unwrap_or(("", id));
    let name = match span {
        "weekly" => "7d",
        "daily" => "24h",
        span => span,
    };
    Some(Window {
        name: name.to_owned(),
        of: (!of.is_empty()).then(|| of.to_owned()),
        used: (1.0 - left) * 100.0,
        resets: bucket.get("reset_time").and_then(seconds),
    })
}

/// The `rate_limits` Codex writes with each `token_count`, and answers with
/// under names of another style.
#[derive(Debug, Deserialize)]
pub(crate) struct CodexLimits {
    #[serde(alias = "limitId")]
    limit_id: Option<String>,
    primary: Option<CodexWindow>,
    secondary: Option<CodexWindow>,
}

#[derive(Debug, Deserialize)]
struct CodexWindow {
    #[serde(alias = "usedPercent")]
    used_percent: f64,
    #[serde(alias = "windowDurationMins")]
    window_minutes: Option<u64>,
    #[serde(alias = "resetsAt")]
    resets_at: Option<u64>,
}

impl CodexLimits {
    /// Others are of single features, such as the reviews.
    pub(crate) fn of_plan(&self) -> bool {
        self.limit_id.as_ref().is_none_or(|id| id == "codex")
    }

    pub(crate) fn read(self, at: u64) -> Option<Limits> {
        if !self.of_plan() {
            return None;
        }
        let windows = [self.primary, self.secondary].into_iter().flatten();
        let windows = windows.map(|window| Window {
            name: window
                .window_minutes
                .map_or_else(|| "limit".to_owned(), span),
            of: None,
            used: window.used_percent,
            resets: window.resets_at,
        });
        Limits::new(windows.collect(), at)
    }
}

/// `300` minutes are `5h`, `10080` are `7d`.
fn span(minutes: u64) -> String {
    const DAY: u64 = 24 * 60;
    match minutes {
        m if m > DAY && m % DAY == 0 => format!("{}d", m / DAY),
        m if m >= 60 && m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

/// The length of a span as [`span`] writes it. One that is not told counts as
/// the longest.
fn minutes(name: &str) -> u64 {
    let unit = match name.chars().last() {
        Some('d') => 24 * 60,
        Some('h') => 60,
        Some('m') => 1,
        _ => return u64::MAX,
    };
    let count = name[..name.len() - 1].parse::<u64>();
    count.map_or(u64::MAX, |count| count.saturating_mul(unit))
}

/// How an agent's program is asked for its limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub arguments: Vec<OsString>,
    /// Written to it at the start. Its input stays open until it answered.
    pub input: &'static str,
}

/// `None` for an agent that cannot be asked.
pub fn question(agent: &str) -> Option<Question> {
    let (arguments, input): (&[&str], _) = match agent {
        // Without the user's hooks and MCP servers, which it does not need.
        "claude" => (
            &[
                "-p",
                "/usage",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--settings",
                r#"{"disableAllHooks":true}"#,
            ],
            "",
        ),
        "codex" => (
            &["app-server"],
            concat!(
                r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"gf","version":"1"}}}"#,
                "\n",
                r#"{"method":"initialized"}"#,
                "\n",
                r#"{"id":2,"method":"account/rateLimits/read"}"#,
                "\n",
            ),
        ),
        "antigravity" => (&["usage", "--json"], ""),
        _ => return None,
    };
    Some(Question {
        arguments: arguments.iter().map(OsString::from).collect(),
        input,
    })
}

/// Reads a line `agent` answered with at `at`. Claude Code answers in prose:
/// its limits are in its settings file then ([`claude_file`]).
pub fn answered(agent: &str, line: &str, at: u64) -> Option<Limits> {
    let line: Value = serde_json::from_str(line).ok()?;
    match agent {
        "codex" => {
            let limits = line.get("result")?.get("rateLimits")?.clone();
            serde_json::from_value::<CodexLimits>(limits).ok()?.read(at)
        }
        "antigravity" => {
            let groups = line.pointer("/command/data/groups")?.as_array()?;
            let buckets = groups.iter().filter_map(|g| g.get("buckets")?.as_array());
            let windows = buckets
                .flatten()
                .filter_map(|b| antigravity_window(b.get("id")?.as_str()?, b));
            Limits::new(windows.collect(), at)
        }
        _ => None,
    }
}

/// The limits Claude Code keeps in the text of its `.claude.json` after
/// `/usage`.
pub fn claude_file(text: &str) -> Option<Limits> {
    #[derive(Deserialize)]
    struct Settings {
        #[serde(rename = "cachedUsageUtilization")]
        cached: Option<Cached>,
    }
    #[derive(Deserialize)]
    struct Cached {
        #[serde(rename = "fetchedAtMs")]
        fetched_ms: u64,
        utilization: ClaudeWindows,
    }
    let cached = serde_json::from_str::<Settings>(text).ok()?.cached?;
    Limits::new(cached.utilization.read(), cached.fetched_ms / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(agent: &str, part: &[u8]) -> Limits {
        match told(agent, part, 7) {
            Some((_, Told::Limits(limits))) => limits,
            other => panic!("{other:?}"),
        }
    }

    fn short(limits: &Limits) -> Vec<(String, u64, Option<u64>)> {
        let windows = limits.windows.iter();
        windows
            .map(|w| (w.name.clone(), w.used.round() as u64, w.resets))
            .collect()
    }

    #[test]
    fn a_status_line_tells_the_limits_and_nothing_else_is_passed_on() {
        let payload = br#"{"session_id":"s","cwd":"/secret","rate_limits":{
            "five_hour":{"used_percentage":38.9,"resets_at":1798795800},
            "seven_day":{"used_percentage":12,"resets_at":1799236800}}}"#;
        let part = told_part("claude", payload).expect("limits");
        assert!(!String::from_utf8_lossy(&part).contains("secret"));
        let limits = limits("claude", &part);
        assert_eq!(limits.at, 7);
        assert_eq!(
            short(&limits),
            [
                ("5h".into(), 39, Some(1_798_795_800)),
                ("7d".into(), 12, Some(1_799_236_800))
            ]
        );
        assert_eq!(told("claude", br#"{"rate_limits":{}}"#, 7), None);
        assert_eq!(told_part("codex", payload), None);

        let payload = br#"{"quota":{
            "gemini-weekly":{"remaining_fraction":0.75,"reset_time":"2027-01-03T02:42:55Z"},
            "other-5h":{"remaining_fraction":0.5,"disabled":true}}}"#;
        let part = told_part("antigravity", payload).expect("limits");
        let limits = self::tests::limits("antigravity", &part);
        assert_eq!(short(&limits), [("7d".into(), 25, Some(1_798_944_175))]);
        assert_eq!(limits.windows[0].of.as_deref(), Some("gemini"));
    }

    #[test]
    fn a_session_without_limits_is_paid_by_use_once_it_was_answered() {
        let line = |tokens: u64| {
            json!({"session_id": "s", "cwd": "/secret",
                "context_window": {"total_input_tokens": tokens}})
            .to_string()
        };
        // Before the first answer that is not known yet.
        assert_eq!(told_part("claude", line(0).as_bytes()), None);
        assert_eq!(told_part("claude", br#"{"session_id":"s"}"#), None);
        let part = told_part("claude", line(900).as_bytes()).expect("told");
        assert!(!String::from_utf8_lossy(&part).contains("secret"));
        assert_eq!(
            told("claude", &part, 7),
            Some((Some("s".into()), Told::ByUse))
        );
    }

    #[test]
    fn the_agents_answers_are_read() {
        let codex = r#"{"id":2,"result":{"rateLimits":{"limitId":"codex",
            "primary":{"usedPercent":7,"windowDurationMins":300,"resetsAt":1800348455},
            "secondary":{"usedPercent":9,"windowDurationMins":10080,"resetsAt":null}}}}"#;
        let limits = answered("codex", codex, 7).expect("read");
        assert_eq!(
            short(&limits),
            [
                ("5h".into(), 7, Some(1_800_348_455)),
                ("7d".into(), 9, None)
            ]
        );
        assert_eq!(answered("codex", r#"{"id":1,"result":{}}"#, 7), None);

        let agy = r#"{"command":{"data":{"groups":[{"buckets":[{"id":"gemini-weekly",
            "remaining_fraction":0.985596,"reset_time":"2027-01-03T02:42:55Z"}]}]}}}"#;
        let limits = answered("antigravity", agy, 7).expect("read");
        assert_eq!(short(&limits), [("7d".into(), 1, Some(1_798_944_175))]);

        let claude = r#"{"cachedUsageUtilization":{"fetchedAtMs":1798782363343,"utilization":{
            "five_hour":{"utilization":39,"resets_at":"2027-01-01T09:30:00+00:00"},
            "seven_day":{"utilization":0,"resets_at":null},"seven_day_opus":null}}}"#;
        let limits = claude_file(claude).expect("read");
        assert_eq!(limits.at, 1_798_782_363);
        assert_eq!(
            short(&limits),
            [
                ("5h".into(), 39, Some(1_798_795_800)),
                ("7d".into(), 0, None)
            ]
        );
        assert_eq!(claude_file("{}"), None);
    }

    #[test]
    fn a_window_that_started_over_is_not_told() {
        let window = |name: &str, used, resets| Window {
            name: name.into(),
            of: None,
            used,
            resets: Some(resets),
        };
        let limits = Limits {
            windows: vec![window("5h", 90.0, 100), window("7d", 40.0, 900)],
            at: 50,
        };
        assert_eq!(limits.nearest(99).map(|w| &*w.name), Some("5h"));
        assert_eq!(limits.nearest(100).map(|w| &*w.name), Some("7d"));
        assert_eq!(limits.nearest(900), None);
    }

    #[test]
    fn the_shortest_span_is_shown_even_with_less_used() {
        let window = |name: &str, used| Window {
            name: name.into(),
            of: None,
            used,
            resets: None,
        };
        let shown = |windows| {
            let limits = Limits { windows, at: 0 };
            limits.nearest(0).map(|w| (w.name.clone(), w.used))
        };
        let week_first = vec![window("7d", 85.0), window("5h", 40.0)];
        assert_eq!(shown(week_first), Some(("5h".into(), 40.0)));
        let groups = vec![window("5h", 10.0), window("5h", 30.0), window("24h", 90.0)];
        assert_eq!(shown(groups), Some(("5h".into(), 30.0)));
        let unnamed = vec![window("limit", 90.0), window("30d", 5.0)];
        assert_eq!(shown(unnamed), Some(("30d".into(), 5.0)));
    }

    #[test]
    fn spans_are_short() {
        assert_eq!(
            [300, 1440, 10_080, 43_200, 90].map(span),
            ["5h", "24h", "7d", "30d", "90m"]
        );
    }
}
