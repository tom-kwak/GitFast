//! How long a session worked and what it cost, read from the agent's own
//! file of the conversation. The agents do not document these files; what
//! does not read as expected is left out (see [`crate::outside`]).
//!
//! - Claude Code: each message of the model repeats its `usage` on every
//!   line it is split over. When a session goes on, earlier ones come again
//!   with their counts emptied. Subagents have files of their
//!   own in `<session>/subagents/`.
//! - Codex: `token_count` carries the sum so far, and comes again without a
//!   new request.
//! - Copilot: each API call has a usage record, and quitting writes a
//!   cumulative snapshot. The snapshot replaces earlier records; a resumed
//!   session can then add more calls.
//!
//! Everything is counted from the file, never added up by gf: reading twice,
//! or in two gfs, cannot count twice.

mod price;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::limits::{CodexLimits, Told};
use price::Tokens;

/// What a search of the web costs with Claude, in nano-dollars.
const WEB_SEARCH: u64 = 10_000_000;

/// What a session took so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    /// When its conversation began (Unix seconds); 0 when not known.
    pub began: u64,
    /// How long its turns took together, with the time they waited for the
    /// user's permission.
    pub worked_ms: u64,
    /// Tokens in and out, with those read from the cache.
    pub tokens: u64,
    /// At the API's list prices, in nano-dollars; a subscription bills
    /// otherwise. `None` when a model it used has no known price.
    pub cost_nanos: Option<u64>,
    /// How long the files were that this was read from: other files have
    /// more to tell.
    pub read_bytes: u64,
}

/// How far each file was read, so that the next time only what was added is.
#[derive(Debug, Default)]
pub struct Readers {
    files: HashMap<PathBuf, Reader>,
    told: Option<Told>,
}

impl Readers {
    /// What the Codex session read since the last call tells of its plan, if
    /// that is new.
    pub fn take_told(&mut self) -> Option<Told> {
        self.told.take()
    }

    /// What the session of `agent` with this `transcript` took. `None` when
    /// that is as in `known`, or cannot be read.
    ///
    /// Reads files, the first time all of them (100 MB was seen): not for
    /// the UI thread.
    pub fn read(&mut self, agent: &str, transcript: &Path, known: Option<&Usage>) -> Option<Usage> {
        let format = match agent {
            "claude" => Format::Claude,
            "codex" => Format::Codex,
            "copilot" => Format::Copilot,
            _ => return None,
        };
        let mut files = vec![transcript.to_owned()];
        if agent == "claude" {
            jsonl_below(&transcript.with_extension("").join("subagents"), &mut files);
        }
        let len = |path: &PathBuf| fs::metadata(path).map_or(0, |m| m.len());
        let read_bytes = files.iter().map(len).sum();
        let already_read = known.is_some_and(|k| k.read_bytes == read_bytes)
            && files.iter().all(|path| self.files.contains_key(path));
        if read_bytes == 0 || already_read {
            return None;
        }
        let mut sum = Usage {
            cost_nanos: Some(0),
            read_bytes,
            ..Usage::default()
        };
        for (i, path) in files.into_iter().enumerate() {
            let reader = self.files.entry(path.clone()).or_default();
            let read = reader.go_on(format, &path);
            if i == 0 {
                read.ok()?;
                sum.began = reader.tally.began_ms.unwrap_or_default() / 1000;
                sum.worked_ms = reader.tally.worked_ms();
            }
            self.told = reader.tally.told.take().or(self.told.take());
            let tally = &reader.tally;
            sum.tokens += tally.tokens;
            sum.cost_nanos = match sum.cost_nanos {
                Some(cost) if !tally.unpriced => Some(cost + tally.cost_nanos),
                _ => None,
            };
        }
        if sum.tokens == 0 {
            sum.cost_nanos = None;
        }
        Some(sum)
    }
}

fn jsonl_below(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        // Not through links, which may lead round in a circle.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            jsonl_below(&path, found);
        } else if path.extension() == Some(OsStr::new("jsonl")) {
            found.push(path);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Format {
    Claude,
    Codex,
    Copilot,
}

#[derive(Debug, Default)]
struct Reader {
    /// Where the first line not read yet begins.
    offset: u64,
    tally: Tally,
}

impl Reader {
    /// Reads the lines added since; one still being written waits.
    fn go_on(&mut self, format: Format, path: &Path) -> io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset {
            // Another file by the same name.
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut file = BufReader::with_capacity(256 * 1024, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = file.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.offset += n as u64;
            match format {
                Format::Claude => self.tally.claude(&line),
                Format::Codex => self.tally.codex(&line),
                Format::Copilot => self.tally.copilot(&line),
            }
        }
    }
}

/// What the lines of one file came to.
#[derive(Debug, Default)]
struct Tally {
    began_ms: Option<u64>,
    /// Of the turns that are over.
    past_ms: u64,
    /// The turn since: when it began, and its latest line.
    turn: Option<(u64, u64)>,
    tokens: u64,
    cost_nanos: u64,
    /// A model without a known price was used.
    unpriced: bool,
    /// Claude: what each message was counted as.
    messages: HashMap<String, Counted>,
    /// Codex: the model of the turn, and the sums so far.
    model: Option<String>,
    sums: CodexSums,
    /// Codex: of the plan, as told last.
    told: Option<Told>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Counted {
    tokens: u64,
    cost_nanos: u64,
}

impl Tally {
    fn worked_ms(&self) -> u64 {
        self.past_ms + self.turn.map_or(0, |(from, to)| to.saturating_sub(from))
    }

    /// A turn begins at `at`, whether the one before was ended or broken
    /// off.
    fn begin(&mut self, at: Option<u64>) {
        self.end();
        self.turn = at.map(|at| (at, at));
    }

    /// The agent was at work at `at`.
    fn go_on(&mut self, at: Option<u64>) {
        if let (Some((_, to)), Some(at)) = (&mut self.turn, at) {
            *to = at.max(*to);
        }
    }

    fn end(&mut self) {
        self.past_ms = self.worked_ms();
        self.turn = None;
    }

    /// When the line was written; the first one is the beginning.
    fn at(&mut self, timestamp: Option<&str>) -> Option<u64> {
        let at = timestamp.and_then(unix_ms);
        self.began_ms = self.began_ms.or(at);
        at
    }

    fn price(&mut self, model: &str, tokens: &Tokens) -> u64 {
        price::cost(model, tokens).unwrap_or_else(|| {
            self.unpriced |= tokens.total() > 0;
            0
        })
    }

    fn claude(&mut self, line: &[u8]) {
        let Ok(line) = serde_json::from_slice::<ClaudeLine>(line) else {
            return;
        };
        let at = self.at(line.timestamp.as_deref());
        match line.kind.as_deref() {
            Some("user") if line.is_meta => {}
            Some("user") if line.tool_use_result.is_none() => self.begin(at),
            Some("user") => self.go_on(at),
            Some("assistant") => {
                self.go_on(at);
                if let Some(message) = line.message {
                    self.claude_message(message);
                }
            }
            _ => {}
        }
    }

    fn claude_message(&mut self, message: ClaudeMessage) {
        let (Some(id), Some(model), Some(usage)) = (message.id, message.model, message.usage)
        else {
            return;
        };
        // A copy of an earlier message, as a session goes on: its counts are
        // emptied, but not those in `cache_creation`.
        let counts = [
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_input_tokens,
            usage.cache_creation_input_tokens,
        ];
        if counts == [0; 4] {
            return;
        }
        let long = usage.cache_creation.map_or(0, |c| c.long);
        let tokens = Tokens {
            fresh: usage.input_tokens,
            cache_read: usage.cache_read_input_tokens,
            cache_write: usage.cache_creation_input_tokens.saturating_sub(long),
            cache_write_long: long,
            output: usage.output_tokens,
        };
        // Fast mode costs twice as much, on each model that has it.
        let times = if usage.speed.as_deref() == Some("fast") {
            2
        } else {
            1
        };
        let searches = usage.server_tool_use.map_or(0, |s| s.web_search_requests);
        let counted = Counted {
            tokens: tokens.total(),
            cost_nanos: self.price(&model, &tokens) * times + searches * WEB_SEARCH,
        };
        // Its later lines may know more of the same message.
        let before = self.messages.insert(id, counted).unwrap_or_default();
        self.tokens = self.tokens + counted.tokens - before.tokens;
        self.cost_nanos = self.cost_nanos + counted.cost_nanos - before.cost_nanos;
    }

    fn codex(&mut self, line: &[u8]) {
        let Ok(line) = serde_json::from_slice::<CodexLine>(line) else {
            return;
        };
        let at = self.at(line.timestamp.as_deref());
        let Some(payload) = line.payload else {
            return;
        };
        match payload.kind.as_deref() {
            Some("task_started") => return self.begin(at),
            Some("task_complete" | "turn_aborted") => {
                self.go_on(at);
                return self.end();
            }
            _ => self.go_on(at),
        }
        if payload.model.is_some() && line.kind.as_deref() == Some("turn_context") {
            self.model = payload.model;
        }
        // The app writes conversations it took over from elsewhere without
        // limits, and without a turn.
        let answered = payload.info.is_some() && self.model.is_some();
        let of_plan = payload
            .rate_limits
            .as_ref()
            .is_none_or(CodexLimits::of_plan);
        let limits = payload.rate_limits.zip(at);
        if let Some(limits) = limits.and_then(|(limits, at)| limits.read(at / 1000)) {
            self.told = Some(Told::Limits(limits));
        } else if answered && of_plan {
            self.told = Some(Told::ByUse);
        }
        if let Some(sums) = payload.info.and_then(|i| i.total_token_usage) {
            let new = sums.since(&self.sums);
            self.sums = sums;
            self.tokens += new.total();
            let model = self.model.take().unwrap_or_default();
            self.cost_nanos += self.price(&model, &new);
            self.model = Some(model);
        }
    }

    fn copilot(&mut self, line: &[u8]) {
        let Ok(line) = serde_json::from_slice::<CopilotLine>(line) else {
            return;
        };
        let at = self.at(line.timestamp.as_deref());
        match line.kind.as_deref() {
            Some("user.message") => self.begin(at),
            // Others, as of hooks, also come between the turns.
            Some(kind)
                if kind.starts_with("assistant.")
                    || kind.starts_with("tool.")
                    || kind == "session.usage_record" =>
            {
                self.go_on(at);
            }
            _ => {}
        }
        if let Some(data) = line.data {
            if let Some(usage) = data.usage {
                let tokens = usage.tokens();
                self.tokens += tokens.total();
                self.cost_nanos += self.price(&usage.model, &tokens);
            }
            if let Some(snapshot) = data.accounting_snapshot {
                self.copilot_snapshot(snapshot);
            }
        }
    }

    fn copilot_snapshot(&mut self, snapshot: CopilotAccountingSnapshot) {
        self.tokens = 0;
        self.cost_nanos = 0;
        self.unpriced = false;
        if snapshot.model_metrics.is_empty() {
            let tokens = snapshot.token_details.tokens();
            self.tokens = tokens.total();
            self.unpriced = self.tokens > 0;
            return;
        }
        for (model, metric) in snapshot.model_metrics {
            let tokens = metric.token_details.tokens();
            self.tokens += tokens.total();
            self.cost_nanos += self.price(&model, &tokens);
        }
    }
}

#[derive(Debug, Deserialize)]
struct CopilotLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    data: Option<CopilotData>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotData {
    usage: Option<CopilotUsage>,
    accounting_snapshot: Option<CopilotAccountingSnapshot>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotUsage {
    #[serde(default)]
    model: String,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    cache_write_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    copilot_usage: CopilotTokenUsage,
}

impl CopilotUsage {
    fn tokens(&self) -> Tokens {
        if !self.copilot_usage.token_details.is_empty() {
            CopilotTokenDetails::from_list(&self.copilot_usage.token_details).tokens()
        } else {
            Tokens {
                fresh: self
                    .input_tokens
                    .saturating_sub(self.cache_read_tokens + self.cache_write_tokens),
                cache_read: self.cache_read_tokens,
                cache_write: self.cache_write_tokens,
                cache_write_long: 0,
                output: self.output_tokens,
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotTokenUsage {
    #[serde(default)]
    token_details: Vec<CopilotTokenDetail>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotTokenDetail {
    #[serde(default)]
    token_type: String,
    #[serde(default)]
    token_count: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotAccountingSnapshot {
    #[serde(default)]
    model_metrics: HashMap<String, CopilotModelMetric>,
    #[serde(default)]
    token_details: CopilotTokenDetails,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotModelMetric {
    #[serde(default)]
    token_details: CopilotTokenDetails,
}

#[derive(Debug, Default, Deserialize)]
struct CopilotTokenDetails(HashMap<String, CopilotTokenCount>);

impl CopilotTokenDetails {
    fn from_list(details: &[CopilotTokenDetail]) -> Self {
        let mut counts = HashMap::new();
        for detail in details {
            counts.insert(
                detail.token_type.clone(),
                CopilotTokenCount {
                    token_count: detail.token_count,
                },
            );
        }
        Self(counts)
    }

    fn tokens(&self) -> Tokens {
        let count = |kind| self.0.get(kind).map_or(0, |detail| detail.token_count);
        Tokens {
            fresh: count("input"),
            cache_read: count("cache_read"),
            cache_write: count("cache_write"),
            cache_write_long: count("cache_write_1h"),
            output: count("output"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotTokenCount {
    #[serde(default)]
    token_count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(default)]
    is_meta: bool,
    /// What a tool gave back: the line is no prompt.
    tool_use_result: Option<IgnoredAny>,
    message: Option<ClaudeMessage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
    server_tool_use: Option<ServerToolUse>,
    speed: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CacheCreation {
    #[serde(default, rename = "ephemeral_1h_input_tokens")]
    long: u64,
}

#[derive(Debug, Deserialize)]
struct ServerToolUse {
    #[serde(default)]
    web_search_requests: u64,
}

#[derive(Debug, Deserialize)]
struct CodexLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    payload: Option<CodexPayload>,
}

#[derive(Debug, Deserialize)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    model: Option<String>,
    info: Option<CodexInfo>,
    rate_limits: Option<CodexLimits>,
}

#[derive(Debug, Deserialize)]
struct CodexInfo {
    total_token_usage: Option<CodexSums>,
}

/// `input` has the cached ones in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct CodexSums {
    #[serde(rename = "input_tokens")]
    input: u64,
    #[serde(rename = "cached_input_tokens")]
    cached: u64,
    #[serde(rename = "cache_write_input_tokens")]
    written: u64,
    #[serde(rename = "output_tokens")]
    output: u64,
}

impl CodexSums {
    /// What was used since the sums were `before`; all of it when they began
    /// anew.
    fn since(&self, before: &Self) -> Tokens {
        let anew = self.input < before.input || self.output < before.output;
        let before = if anew { Self::default() } else { *before };
        let cache_read = self.cached.saturating_sub(before.cached);
        let cache_write = self.written.saturating_sub(before.written);
        Tokens {
            fresh: (self.input - before.input).saturating_sub(cache_read + cache_write),
            cache_read,
            cache_write,
            cache_write_long: 0,
            output: self.output - before.output,
        }
    }
}

/// `2027-01-01T04:50:40.129Z` in Unix milliseconds; the agents write UTC.
pub(crate) fn unix_ms(text: &str) -> Option<u64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    let three = |text: &str, by: char| -> Option<[u64; 3]> {
        let mut parts = text.splitn(3, by).map(|p| p.parse().ok());
        Some([parts.next()??, parts.next()??, parts.next()??])
    };
    let [year, month, day] = three(date, '-')?;
    let [hour, minute, second] = three(time, ':')?;
    if !(1970..10_000).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant's algorithm: years from March, so that a leap day is
    // the last one.
    let y = year - u64::from(month <= 2);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = y * 365 + y / 4 - y / 100 + y / 400 + of_year - 719_468;
    let ms = format!("{fraction:0<3}").get(..3)?.parse::<u64>().ok()?;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + ms)
}

#[cfg(test)]
mod tests;
