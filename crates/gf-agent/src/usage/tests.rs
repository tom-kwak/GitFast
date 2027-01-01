use std::io::Write;

use serde_json::{Value, json};

use super::*;

struct Log {
    dir: tempfile::TempDir,
    readers: Readers,
    agent: &'static str,
}

impl Log {
    fn new(agent: &'static str, lines: &[Value]) -> Self {
        let log = Self {
            dir: tempfile::tempdir().expect("dir"),
            readers: Readers::default(),
            agent,
        };
        log.add("s.jsonl", lines);
        log
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.dir.path().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        let mut file = File::options()
            .create(true)
            .append(true)
            .open(path)
            .expect("open");
        file.write_all(text.as_bytes()).expect("write");
    }

    fn add(&self, name: &str, lines: &[Value]) {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.write(name, &text);
    }

    fn read(&mut self, known: Option<&Usage>) -> Option<Usage> {
        let path = self.dir.path().join("s.jsonl");
        self.readers.read(self.agent, &path, known)
    }

    fn usage(&mut self) -> Usage {
        self.read(None).expect("usage")
    }
}

fn at(clock: &str) -> String {
    format!("2027-01-01T{clock}Z")
}

fn prompt(clock: &str) -> Value {
    json!({"type": "user", "timestamp": at(clock), "message": {"content": "hi"}})
}

fn result(clock: &str) -> Value {
    json!({"type": "user", "timestamp": at(clock), "toolUseResult": {"stdout": ""},
        "message": {"content": [{"type": "tool_result"}]}})
}

fn answer(clock: &str, id: &str, model: &str, output: u64) -> Value {
    json!({"type": "assistant", "timestamp": at(clock), "message": {
        "id": id, "model": model, "usage": {"input_tokens": 0, "output_tokens": output}}})
}

const OPUS: &str = "claude-opus-5-6";

#[test]
fn a_message_on_several_lines_counts_once_as_its_last_line_says() {
    let mut log = Log::new(
        "claude",
        &[
            prompt("10:00:00.000"),
            answer("10:00:05.000", "m1", OPUS, 10),
            answer("10:00:06.000", "m1", OPUS, 30),
            answer("10:00:07.000", "m2", OPUS, 70),
            // A copy, as Claude Code writes it when the session goes on.
            json!({"type": "assistant", "timestamp": at("10:00:07.500"), "message": {
                "id": "m1", "model": OPUS, "usage": {"input_tokens": 0, "output_tokens": 0,
                    "cache_creation": {"ephemeral_1h_input_tokens": 40}}}}),
        ],
    );
    let usage = log.usage();
    assert_eq!((usage.tokens, usage.cost_nanos), (100, Some(100 * 20_000)));
    assert_eq!(usage.worked_ms, 7_500);
    assert_eq!(usage.began * 1000, unix_ms(&at("10:00:00")).expect("time"));
}

#[test]
fn the_kinds_of_tokens_of_claude_are_told_apart() {
    let usage = json!({"input_tokens": 1, "output_tokens": 2, "cache_read_input_tokens": 1000,
        "cache_creation_input_tokens": 50, "cache_creation": {"ephemeral_1h_input_tokens": 40},
        "server_tool_use": {"web_search_requests": 1}});
    let line = |speed: &str| {
        let mut usage = usage.clone();
        usage["speed"] = speed.into();
        json!({"type": "assistant", "message": {"id": speed, "model": OPUS, "usage": usage}})
    };
    let one = 4_000 + 2 * 20_000 + 1000 * 200 + 10 * 5_000 + 40 * 8_000;
    let mut log = Log::new("claude", &[line("standard")]);
    assert_eq!(log.usage().cost_nanos, Some(one + WEB_SEARCH));
    log.add("s.jsonl", &[line("fast")]);
    let usage = log.usage();
    assert_eq!(usage.cost_nanos, Some(3 * one + 2 * WEB_SEARCH));
    assert_eq!(usage.tokens, 2 * 1053);
}

#[test]
fn only_the_turns_count_as_work_not_the_time_between() {
    let mut log = Log::new(
        "claude",
        &[
            prompt("10:00:00"),
            answer("10:00:10", "m1", OPUS, 1),
            result("10:01:00"),
            // Broken off there; another prompt an hour later.
            prompt("11:00:00"),
            answer("11:00:05", "m2", OPUS, 1),
            json!({"type": "user", "isMeta": true, "timestamp": at("12:00:00")}),
        ],
    );
    assert_eq!(log.usage().worked_ms, 65_000);
}

#[test]
fn what_subagents_used_counts_but_their_time_runs_within_the_turn() {
    let mut log = Log::new(
        "claude",
        &[prompt("10:00:00"), answer("10:00:10", "m1", OPUS, 1)],
    );
    let sub = [prompt("10:00:01"), answer("10:00:09", "m2", OPUS, 2)];
    log.add("s/subagents/agent-a.jsonl", &sub);
    log.add("s/subagents/workflows/w/agent-b.jsonl", &sub);
    let usage = log.usage();
    assert_eq!((usage.tokens, usage.worked_ms), (5, 10_000));
    // One that goes on makes the session worth reading again.
    log.add(
        "s/subagents/agent-a.jsonl",
        &[answer("10:00:09", "m3", OPUS, 4)],
    );
    assert_eq!(log.read(Some(&usage)).expect("more").tokens, 9);
}

#[test]
fn a_model_without_a_price_leaves_the_cost_out() {
    let mut log = Log::new("claude", &[answer("10:00:00", "m1", OPUS, 1)]);
    // Claude Code's own messages, which used nothing.
    log.add("s.jsonl", &[answer("10:00:01", "m2", "<synthetic>", 0)]);
    assert_eq!(log.usage().cost_nanos, Some(20_000));
    log.add("s.jsonl", &[answer("10:00:02", "m3", "claude-new-9", 5)]);
    let usage = log.usage();
    assert_eq!((usage.tokens, usage.cost_nanos), (6, None));
}

#[test]
fn a_file_is_read_on_from_its_last_whole_line() {
    let mut log = Log::new("claude", &[answer("10:00:00", "m1", OPUS, 1)]);
    let first = log.usage();
    assert_eq!(log.read(Some(&first)), None, "nothing new");
    let next = answer("10:00:01", "m2", OPUS, 2).to_string();
    let (start, rest) = next.split_at(40);
    log.write("s.jsonl", start);
    assert_eq!(log.usage().tokens, 1);
    log.write("s.jsonl", &format!("{rest}\nnot json\n"));
    assert_eq!(log.usage().tokens, 3);
    // Read at once, it says the same.
    log.readers = Readers::default();
    assert_eq!(log.usage().tokens, 3);

    fs::remove_file(log.dir.path().join("s.jsonl")).expect("remove");
    assert_eq!(log.read(None), None);
    log.add("s.jsonl", &[answer("10:00:00", "m9", OPUS, 7)]);
    assert_eq!(log.usage().tokens, 7, "another file of that name");
}

fn codex(clock: &str, payload: Value) -> Value {
    json!({"type": "event_msg", "timestamp": at(clock), "payload": payload})
}

fn sums(clock: &str, input: u64, cached: u64, output: u64) -> Value {
    codex(
        clock,
        json!({"type": "token_count", "info": {"total_token_usage": {
            "input_tokens": input, "cached_input_tokens": cached, "output_tokens": output}}}),
    )
}

#[test]
fn the_sums_of_codex_are_not_added_up_again() {
    let model = json!({"type": "turn_context", "timestamp": at("10:00:00"),
        "payload": {"model": "gpt-6-luna"}});
    let mut log = Log::new(
        "codex",
        &[
            codex("10:00:00", json!({"type": "task_started"})),
            model,
            sums("10:00:05", 200_000, 150_000, 10),
            sums("10:00:06", 200_000, 150_000, 10),
            // Two requests, neither of them long.
            sums("10:00:08", 400_000, 340_000, 30),
            codex("10:00:09", json!({"type": "task_complete"})),
            codex("10:30:00", json!({"type": "token_count", "info": null})),
            codex("11:00:00", json!({"type": "task_started"})),
            codex("11:00:01", json!({"type": "turn_aborted"})),
        ],
    );
    let usage = log.usage();
    assert_eq!(usage.tokens, 400_030);
    assert_eq!(
        usage.cost_nanos,
        Some(60_000 * 100 + 340_000 * 10 + 30 * 500)
    );
    assert_eq!(usage.worked_ms, 10_000);
}

#[test]
fn codex_tells_the_limits_of_the_plan() {
    let told = |clock: &str, id: &str, used: f64| {
        let limits = json!({"limit_id": id, "secondary": null,
            "primary": {"used_percent": used, "window_minutes": 300, "resets_at": 9}});
        codex(
            clock,
            json!({"type": "token_count", "info": null, "rate_limits": limits}),
        )
    };
    let mut log = Log::new(
        "codex",
        &[
            told("10:00:00", "codex", 7.0),
            told("10:00:05", "codex", 8.0),
            told("10:00:06", "codex_review", 90.0),
            codex("10:00:07", json!({"type": "token_count", "info": null})),
        ],
    );
    log.usage();
    let Some(Told::Limits(limits)) = log.readers.take_told() else {
        panic!("no limits");
    };
    assert_eq!(
        (&*limits.windows[0].name, limits.windows[0].used),
        ("5h", 8.0)
    );
    assert_eq!(limits.at % 60, 5);
    assert_eq!(log.readers.take_told(), None);
}

#[test]
fn codex_without_limits_is_paid_by_use() {
    let count = || {
        let sums = json!({"input_tokens": 10, "output_tokens": 1});
        json!({"type": "token_count", "rate_limits": null, "info": {"total_token_usage": sums}})
    };
    // A conversation taken over from elsewhere has no turn.
    let mut log = Log::new("codex", &[codex("10:00:00", count())]);
    log.usage();
    assert_eq!(log.readers.take_told(), None);

    let turn = json!({"type": "turn_context", "timestamp": at("10:00:00"),
        "payload": {"model": "gpt-5.5"}});
    let mut log = Log::new("codex", &[turn, codex("10:00:01", count())]);
    log.usage();
    assert_eq!(log.readers.take_told(), Some(Told::ByUse));
}

#[test]
fn a_new_run_reconstructs_how_an_unchanged_session_is_paid_for() {
    let count = json!({"input_tokens": 10, "output_tokens": 1});
    let turn = json!({"type": "turn_context", "timestamp": at("10:00:00"),
        "payload": {"model": "gpt-5.5"}});
    let info = codex(
        "10:00:01",
        json!({"type": "token_count", "rate_limits": null, "info": {
            "total_token_usage": count
        }}),
    );
    let mut log = Log::new("codex", &[turn, info]);
    let usage = log.usage();
    assert_eq!(log.readers.take_told(), Some(Told::ByUse));

    log.readers = Readers::default();
    assert_eq!(log.read(Some(&usage)), Some(usage));
    assert_eq!(log.readers.take_told(), Some(Told::ByUse));
}

#[test]
fn copilot_tells_the_time_and_tokens() {
    let line = |clock: &str, kind: &str| json!({"type": kind, "timestamp": at(clock)});
    let mut log = Log::new(
        "copilot",
        &[
            line("10:00:00", "session.start"),
            line("10:01:00", "user.message"),
            line("10:01:30", "assistant.turn_end"),
            json!({"type": "session.usage_record", "timestamp": at("10:01:31"),
            "data": {"usage": {
                "model": "gpt-6-luna",
                "copilotUsage": {"tokenDetails": [
                    {"tokenType": "input", "tokenCount": 40},
                    {"tokenType": "cache_read", "tokenCount": 800},
                    {"tokenType": "cache_write", "tokenCount": 50},
                    {"tokenType": "cache_write_1h", "tokenCount": 10},
                    {"tokenType": "output", "tokenCount": 10}
                ]}
            }}}),
            line("10:40:00", "hook.start"),
            line("10:50:00", "session.shutdown"),
        ],
    );
    let usage = log.usage();
    assert_eq!(
        (usage.worked_ms, usage.tokens, usage.cost_nanos),
        (31_000, 910, Some(25_250))
    );
}

#[test]
fn copilot_shutdown_is_an_absolute_total_and_resume_goes_on() {
    let record = |clock: &str, input: u64, output: u64| {
        json!({"type": "session.usage_record", "timestamp": at(clock),
            "data": {"usage": {"model": "gpt-6-luna",
                "inputTokens": input, "outputTokens": output}}})
    };
    let mut log = Log::new(
        "copilot",
        &[
            json!({"type": "user.message", "timestamp": at("10:00:00")}),
            record("10:00:01", 10, 1),
            json!({"type": "session.shutdown", "timestamp": at("10:00:02"),
            "data": {"accountingSnapshot": {
                "modelMetrics": {"gpt-6-luna": {
                    "tokenDetails": {
                        "input": {"tokenCount": 20},
                        "output": {"tokenCount": 2}
                    }
                }}
            }}}),
        ],
    );
    let usage = log.usage();
    assert_eq!((usage.tokens, usage.cost_nanos), (22, Some(3_000)));

    log.add("s.jsonl", &[record("10:10:01", 5, 1)]);
    let usage = log.read(Some(&usage)).expect("resumed");
    assert_eq!((usage.tokens, usage.cost_nanos), (28, Some(4_000)));
}

#[test]
fn an_agent_whose_files_are_not_known_has_none() {
    let mut log = Log::new("antigravity", &[prompt("10:00:00")]);
    assert_eq!(log.read(None), None);
}

#[test]
fn times_are_read_as_utc() {
    assert_eq!(unix_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(unix_ms("2024-02-29T12:30:15.25Z"), Some(1_709_209_815_250));
    assert_eq!(unix_ms("2027-01-01T04:50:40.129Z"), Some(1_798_779_040_129));
    for odd in [
        "",
        "2027-01-01",
        "2027-13-01T00:00:00Z",
        "2027-01-01T00:00:00+09:00",
    ] {
        assert_eq!(unix_ms(odd), None, "{odd}");
    }
}
