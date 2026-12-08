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
    /// Copilot's `events.jsonl`; the last request is the one asked.
    Copilot,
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
        Some(Self {
            kind: Kind::Copilot,
            transcript_path: home
                .join("session-state")
                .join(session)
                .join("events.jsonl"),
        })
    }

    fn rejected(&self, bytes: &[u8], session: &str) -> bool {
        match &self.kind {
            Kind::Claude { prompt_id } => denied(bytes, session, prompt_id),
            Kind::Copilot => copilot_turned_down(bytes),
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

/// Whether the last permission request in Copilot's event log was answered
/// other than by approval (Esc cancels it, No denies it).
fn copilot_turned_down(bytes: &[u8]) -> bool {
    let mut asked: Option<String> = None;
    let mut turned_down = false;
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
        let id = record["data"]["requestId"].as_str();
        match record["type"].as_str() {
            Some("permission.requested") => {
                asked = id.map(str::to_owned);
                turned_down = false;
            }
            Some("permission.completed") if id.is_some() && id == asked.as_deref() => {
                turned_down = record["data"]["result"]["kind"]
                    .as_str()
                    .is_some_and(|kind| kind != "approved");
            }
            _ => {}
        }
    }
    turned_down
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
        let asked_again = format!(
            "{text}{}\n",
            r#"{"type":"permission.requested","data":{"requestId":"next"}}"#
        );
        assert!(
            !copilot_turned_down(asked_again.as_bytes()),
            "a new request"
        );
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
        tokio::fs::write(log.join("events.jsonl"), CANCELLED)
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
