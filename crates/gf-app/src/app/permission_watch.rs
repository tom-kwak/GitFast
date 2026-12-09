//! Observe permission prompts the user turned down, which the agents'
//! interactive hooks leave out: Claude records the denial in its transcript,
//! Copilot the cancelled request in its session's event log.

use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::oneshot;

const TAIL_BYTES: u64 = 256 * 1024;

/// A permission prompt to watch, and where its answer is recorded.
pub(super) struct Request {
    kind: Kind,
    transcript_path: PathBuf,
}

enum Kind {
    /// Claude's transcript; denials name the prompt.
    Claude { prompt_id: String },
    /// Copilot's `events.jsonl`; the last request is the one asked, unless
    /// it was answered before the notice came (`since`, Unix milliseconds):
    /// the notice names no request and may come before it is logged.
    Copilot { since: i64 },
}

#[derive(Deserialize)]
struct ClaudeHook {
    prompt_id: String,
    transcript_path: PathBuf,
}

impl Request {
    /// From Claude's `PermissionRequest` hook.
    pub(super) fn claude(payload: &[u8], session: &str) -> Option<Self> {
        let hook: ClaudeHook = serde_json::from_slice(payload).ok()?;
        if !uuid_like(session)
            || !uuid_like(&hook.prompt_id)
            || !hook.transcript_path.is_absolute()
            || hook.transcript_path.file_stem()?.to_str()? != session
            || hook.transcript_path.extension()?.to_str()? != "jsonl"
        {
            return None;
        }
        Some(Self {
            kind: Kind::Claude {
                prompt_id: hook.prompt_id,
            },
            transcript_path: hook.transcript_path,
        })
    }

    /// For Copilot's permission notice in `session`, whose log is in the
    /// Copilot home folder `home` (its hooks name no log).
    pub(super) fn copilot(home: &Path, session: &str) -> Option<Self> {
        if !uuid_like(session) || !home.is_absolute() {
            return None;
        }
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())?;
        Some(Self {
            kind: Kind::Copilot { since },
            transcript_path: home
                .join("session-state")
                .join(session)
                .join("events.jsonl"),
        })
    }

    fn rejected(&self, bytes: &[u8], session: &str) -> bool {
        match &self.kind {
            Kind::Claude { prompt_id } => denied(bytes, session, prompt_id),
            Kind::Copilot { since } => copilot_last(bytes).is_some_and(|last| {
                last.answer == Some(Answer::TurnedDown)
                    // An earlier prompt's answer, logged before this notice.
                    && last.answered_at.is_none_or(|at| at >= *since)
            }),
        }
    }

    pub(super) async fn denied(self, session: &str, mut stop: oneshot::Receiver<()>) -> bool {
        let mut interval = tokio::time::interval(Duration::from_millis(400));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut seen = None;
        tokio::select! {
            _ = &mut stop => false,
            resolved = async {
                loop {
                    interval.tick().await;
                    match self.read_changed_tail(seen).await {
                        Ok(Some((revision, bytes))) => {
                            seen = Some(revision);
                            if self.rejected(&bytes, session) {
                                return true;
                            }
                        }
                        Ok(None) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => return false,
                    }
                }
            } => resolved,
        }
    }

    async fn read_changed_tail(
        &self,
        seen: Option<Revision>,
    ) -> io::Result<Option<(Revision, Vec<u8>)>> {
        let meta = tokio::fs::symlink_metadata(&self.transcript_path).await?;
        if !meta.is_file() {
            return Err(io::Error::other("agent transcript is not a regular file"));
        }
        let revision = (meta.len(), meta.modified().ok());
        if seen == Some(revision) {
            return Ok(None);
        }
        let offset = meta.len().saturating_sub(TAIL_BYTES);
        let mut file = tokio::fs::File::open(&self.transcript_path).await?;
        file.seek(SeekFrom::Start(offset)).await?;
        let mut bytes = Vec::new();
        (&mut file).take(TAIL_BYTES).read_to_end(&mut bytes).await?;
        if offset != 0 {
            let first_line = bytes.iter().position(|&byte| byte == b'\n');
            bytes.drain(..first_line.map_or(bytes.len(), |position| position + 1));
        }
        Ok(Some((revision, bytes)))
    }
}

type Revision = (u64, Option<SystemTime>);

fn uuid_like(value: &str) -> bool {
    value.len() == 36
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn denied(bytes: &[u8], session: &str, prompt: &str) -> bool {
    bytes.rsplit(|&byte| byte == b'\n').any(|line| {
        // Most lines contain prompts, output or ordinary tool use. Skip them
        // before decoding a record.
        if !line
            .windows(b"user-rejected".len())
            .any(|part| part == b"user-rejected")
        {
            return false;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            return false;
        };
        record["type"] == "user"
            && record["sessionId"] == session
            && record["promptId"] == prompt
            && record["toolDenialKind"] == "user-rejected"
            && record["toolDenialBeforeRun"] == true
            && record["message"]["content"]
                .as_array()
                .is_some_and(|blocks| {
                    blocks.iter().any(|block| {
                        block["type"] == "tool_result"
                            && block["is_error"] == true
                            && block["tool_use_id"]
                                .as_str()
                                .is_some_and(|id| !id.is_empty())
                    })
                })
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Approved,
    /// Esc cancels it, No denies it.
    TurnedDown,
}

/// The last permission request in Copilot's event log.
#[derive(Debug, PartialEq, Eq)]
struct LastRequest {
    id: String,
    /// `None` while it is still asked.
    answer: Option<Answer>,
    /// When it was answered (Unix milliseconds), if the log says.
    answered_at: Option<i64>,
}

/// The last permission request in Copilot's event log, and its answer.
fn copilot_last(bytes: &[u8]) -> Option<LastRequest> {
    let mut last: Option<LastRequest> = None;
    for line in bytes.split(|&byte| byte == b'\n') {
        // Skip prompts, output and tool calls before decoding a record.
        if !line
            .windows(b"\"permission.".len())
            .any(|part| part == b"\"permission.")
        {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(id) = record["data"]["requestId"].as_str() else {
            continue;
        };
        match record["type"].as_str() {
            Some("permission.requested") => {
                last = Some(LastRequest {
                    id: id.to_owned(),
                    answer: None,
                    answered_at: None,
                });
            }
            Some("permission.completed") => {
                if let Some(l) = last.as_mut().filter(|l| l.id == id) {
                    l.answer = Some(copilot_answer(
                        record["data"]["result"]["kind"].as_str().unwrap_or(""),
                    ));
                    l.answered_at = record["timestamp"].as_str().and_then(unix_millis);
                }
            }
            _ => {}
        }
    }
    last
}

/// Only a known refusal counts as one: `cancelled` (Esc) or a `denied…`
/// kind. Any other kind (`approved`, an approval for the session, one not
/// seen yet) leaves the prompt as it is until the next hook event.
fn copilot_answer(kind: &str) -> Answer {
    if kind == "cancelled" || kind.starts_with("denied") {
        Answer::TurnedDown
    } else {
        Answer::Approved
    }
}

/// Unix milliseconds of a UTC time as Copilot logs it
/// (`2026-12-08T01:11:49.246Z`); `None` for any other form.
fn unix_millis(time: &str) -> Option<i64> {
    let (date, rest) = time.strip_suffix('Z')?.split_once('T')?;
    let mut ymd = date.splitn(3, '-').map(str::parse::<i64>);
    let (y, m, d) = (ymd.next()?.ok()?, ymd.next()?.ok()?, ymd.next()?.ok()?);
    let (clock, fraction) = rest.split_once('.').unwrap_or((rest, "0"));
    let mut hms = clock.splitn(3, ':').map(str::parse::<i64>);
    let (h, min, sec) = (hms.next()?.ok()?, hms.next()?.ok()?, hms.next()?.ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || fraction.is_empty() {
        return None;
    }
    // Milliseconds: the first three digits of the fraction.
    let digits: String = fraction.chars().chain("00".chars()).take(3).collect();
    let millis = digits.parse::<i64>().ok()?;
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + min) * 60_000 + sec * 1000 + millis)
}

/// Whether the last permission request in Copilot's event log was turned
/// down.
#[cfg(test)]
fn copilot_turned_down(bytes: &[u8]) -> bool {
    copilot_last(bytes).is_some_and(|l| l.answer == Some(Answer::TurnedDown))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "02a5b78e-1320-46c2-91f6-87de2a9d67a5";
    const PROMPT: &str = "b8209b9c-3afb-4277-a860-6f53d730af5a";
    const RECORD: &[u8] =
        include_bytes!("../../../gf-agent/tests/fixtures/claude-permission/05-user-rejected.jsonl");

    #[tokio::test]
    async fn wakes_when_claude_appends_a_user_denial_for_this_prompt() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join(format!("{SESSION}.jsonl"));
        let mut transcript = vec![b' '; TAIL_BYTES as usize + 7];
        transcript.extend_from_slice(b"\n");
        tokio::fs::write(&path, &transcript)
            .await
            .expect("initial transcript");
        let request = Request {
            kind: Kind::Claude {
                prompt_id: PROMPT.to_owned(),
            },
            transcript_path: path.clone(),
        };
        let (keep, watch) = oneshot::channel();
        let waiting = tokio::spawn(async move { request.denied(SESSION, watch).await });
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert!(!waiting.is_finished());
        transcript.extend_from_slice(RECORD);
        tokio::fs::write(path, transcript).await.expect("denial");
        assert!(
            tokio::time::timeout(Duration::from_secs(3), waiting)
                .await
                .expect("watch completed")
                .expect("watch result")
        );
        drop(keep);
    }

    #[test]
    fn ignores_denials_from_another_prompt_or_session_and_unrelated_errors() {
        assert!(denied(RECORD, SESSION, PROMPT));
        assert!(!denied(RECORD, SESSION, "old prompt"));
        assert!(!denied(RECORD, "other session", PROMPT));
        let mut record: Value = serde_json::from_slice(RECORD).expect("denial record");
        record["toolDenialKind"] = Value::String("rule".into());
        assert!(!denied(
            &serde_json::to_vec(&record).expect("JSON"),
            SESSION,
            PROMPT
        ));
    }

    const CANCELLED: &[u8] =
        include_bytes!("../../../gf-agent/tests/fixtures/copilot-permission/04-cancelled.jsonl");

    #[test]
    fn copilot_turns_down_only_the_last_request_and_not_an_approval() {
        assert!(copilot_turned_down(CANCELLED));
        let text = std::str::from_utf8(CANCELLED).expect("UTF-8");
        let asked: String = text
            .lines()
            .take_while(|line| !line.contains("\"abort\""))
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(!copilot_turned_down(asked.as_bytes()), "still asking");
        let approved = text.replace("\"kind\":\"cancelled\"", "\"kind\":\"approved\"");
        assert!(!copilot_turned_down(approved.as_bytes()));
        for kind in ["approved-for-session", "something-new"] {
            let other = text.replace("\"kind\":\"cancelled\"", &format!("\"kind\":\"{kind}\""));
            assert!(!copilot_turned_down(other.as_bytes()), "{kind}");
        }
        let denied = text.replace(
            "\"kind\":\"cancelled\"",
            "\"kind\":\"denied-interactively-by-user\"",
        );
        assert!(copilot_turned_down(denied.as_bytes()));
        let asked_again = format!(
            "{text}{}\n",
            r#"{"type":"permission.requested","data":{"requestId":"next"}}"#
        );
        assert!(
            !copilot_turned_down(asked_again.as_bytes()),
            "a new request"
        );
    }

    #[test]
    fn reads_copilot_times() {
        assert_eq!(unix_millis("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            unix_millis("2026-12-08T01:11:49.246Z"),
            Some(1_796_692_309_246)
        );
        assert_eq!(unix_millis("2000-03-01T00:00:01Z"), Some(951_868_801_000));
        assert_eq!(unix_millis("2026-12-08 01:11:49Z"), None);
        assert_eq!(unix_millis("yesterday"), None);
    }

    /// The notice for a new prompt may come before Copilot logs it: an
    /// earlier prompt turned down does not end the new one.
    #[tokio::test]
    async fn an_earlier_turned_down_request_does_not_end_a_new_prompt() {
        let home = tempfile::tempdir().expect("temp");
        let request = Request::copilot(home.path(), SESSION).expect("request");
        let log = home.path().join("session-state").join(SESSION);
        std::fs::create_dir_all(&log).expect("session folder");
        tokio::fs::write(log.join("events.jsonl"), CANCELLED)
            .await
            .expect("log");
        let (keep, watch) = oneshot::channel();
        let waiting = tokio::spawn(async move { request.denied(SESSION, watch).await });
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert!(
            !waiting.is_finished(),
            "the earlier request is not this one"
        );
        let text = std::str::from_utf8(CANCELLED).expect("UTF-8");
        let next = format!(
            "{text}{}\n{}\n",
            r#"{"type":"permission.requested","data":{"requestId":"next"}}"#,
            r#"{"type":"permission.completed","data":{"requestId":"next","result":{"kind":"cancelled"}}}"#
        );
        tokio::fs::write(log.join("events.jsonl"), next)
            .await
            .expect("log");
        assert!(
            tokio::time::timeout(Duration::from_secs(3), waiting)
                .await
                .expect("watch completed")
                .expect("watch result")
        );
        drop(keep);
    }

    #[tokio::test]
    async fn wakes_when_copilot_logs_a_cancelled_request() {
        let home = tempfile::tempdir().expect("temp");
        let request = Request::copilot(home.path(), SESSION).expect("request");
        let log = home.path().join("session-state").join(SESSION);
        std::fs::create_dir_all(&log).expect("session folder");
        assert_eq!(request.transcript_path, log.join("events.jsonl"));
        assert!(Request::copilot(home.path(), "../x").is_none());
        let (keep, watch) = oneshot::channel();
        let waiting = tokio::spawn(async move { request.denied(SESSION, watch).await });
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert!(!waiting.is_finished(), "no log yet");
        // Answered after the notice: the captured log, moved later.
        let later = std::str::from_utf8(CANCELLED)
            .expect("UTF-8")
            .replace("\"2026-12-08T", "\"2999-12-08T");
        tokio::fs::write(log.join("events.jsonl"), later)
            .await
            .expect("log");
        assert!(
            tokio::time::timeout(Duration::from_secs(3), waiting)
                .await
                .expect("watch completed")
                .expect("watch result")
        );
        drop(keep);
    }
}
