//! Observe confirmed user denials that Claude's interactive hooks omit.

use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::oneshot;

const TAIL_BYTES: u64 = 256 * 1024;

#[derive(Deserialize)]
pub(super) struct Request {
    prompt_id: String,
    transcript_path: PathBuf,
}

impl Request {
    pub(super) fn from_hook(payload: &[u8], session: &str) -> Option<Self> {
        let request: Self = serde_json::from_slice(payload).ok()?;
        if !uuid_like(session)
            || !uuid_like(&request.prompt_id)
            || !request.transcript_path.is_absolute()
            || request.transcript_path.file_stem()?.to_str()? != session
            || request.transcript_path.extension()?.to_str()? != "jsonl"
        {
            return None;
        }
        Some(request)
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
                            if denied(&bytes, session, &self.prompt_id) {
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
            return Err(io::Error::other("Claude transcript is not a regular file"));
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
            prompt_id: PROMPT.to_owned(),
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
}
