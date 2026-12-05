//! The local socket between gf and `gf-agent-hook`: a Unix domain socket on
//! macOS and Linux, a named pipe on Windows. This module is the agent
//! crates' one place for operating system differences (DEVELOPMENT.md §4-1).
//!
//! One connection carries one event: a header line, then the hook's JSON
//! exactly as the agent wrote it.
//!
//! ```text
//! gf-agent/1 <provider> <terminal or ->\n
//! {"session_id": …}
//! ```

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the bridge sends events; set by gf in the shells it starts.
pub const SOCKET_ENV: &str = "GF_AGENT_SOCKET";
/// Which gf shell the agent runs in; set by gf in the shells it starts.
pub const TERMINAL_ENV: &str = "GF_TERMINAL_ID";
/// Events past this size are dropped (a hook's tool output can be large).
pub const MAX_EVENT: usize = 4 << 20;
/// How long the bridge waits on gf before giving up. The agent waits for
/// its hook, so the bridge must never hold it up.
pub const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// How long gf waits for one connection to finish sending.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(1);

const MAGIC: &str = "gf-agent/1";
/// Room for the header line on top of [`MAX_EVENT`].
const MAX_HEADER: usize = 256;

/// One event as received from the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The provider key the hook was installed with (`claude`, `codex` …).
    pub provider: String,
    /// The gf shell the agent runs in, when it runs in one.
    pub terminal: Option<String>,
    /// The hook's JSON input.
    pub payload: Vec<u8>,
}

impl Envelope {
    /// Whether `name` can travel in the header: short, lower-case ASCII,
    /// digits and `-`/`_`.
    pub fn valid_name(name: &str) -> bool {
        (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    }

    pub fn encode(&self) -> Vec<u8> {
        let terminal = self.terminal.as_deref().unwrap_or("-");
        let mut out = format!("{MAGIC} {} {terminal}\n", self.provider).into_bytes();
        out.extend_from_slice(&self.payload);
        out
    }

    /// `None` for anything that is not a well-formed event.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut parts = header.split(' ');
        if parts.next()? != MAGIC {
            return None;
        }
        let provider = parts.next()?;
        let terminal = parts.next()?;
        if parts.next().is_some() || !Self::valid_name(provider) {
            return None;
        }
        let terminal = match terminal {
            "-" => None,
            name if Self::valid_name(name) => Some(name.to_owned()),
            _ => return None,
        };
        Some(Self {
            provider: provider.to_owned(),
            terminal,
            payload: bytes[end + 1..].to_vec(),
        })
    }
}

/// The endpoint for the gf process `pid`. On Unix the socket lives in
/// `dir`, which should be private to the user; Windows pipes have their
/// own namespace and ignore it.
pub fn endpoint(dir: &Path, pid: u32) -> PathBuf {
    #[cfg(unix)]
    {
        dir.join(format!("gf-{pid}.sock"))
    }
    #[cfg(windows)]
    {
        let _ = dir;
        PathBuf::from(format!(r"\\.\pipe\gf-agent-{pid}"))
    }
}

/// Sends one event (blocking, for the bridge). Fails fast when nothing
/// listens.
pub fn send(endpoint: &Path, envelope: &Envelope) -> io::Result<()> {
    let bytes = envelope.encode();
    #[cfg(unix)]
    {
        let mut stream = std::os::unix::net::UnixStream::connect(endpoint)?;
        stream.set_write_timeout(Some(SEND_TIMEOUT))?;
        stream.write_all(&bytes)?;
        stream.shutdown(std::net::Shutdown::Write)
    }
    #[cfg(windows)]
    {
        // Opening fails at once with ERROR_PIPE_BUSY when gf has no free
        // instance, and gf reads every connection to the end.
        let mut pipe = std::fs::OpenOptions::new().write(true).open(endpoint)?;
        pipe.write_all(&bytes)?;
        pipe.flush()
    }
}

/// gf's side: accepts connections and reads one event from each.
#[derive(Debug)]
pub struct Listener {
    path: PathBuf,
    #[cfg(unix)]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    inner: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl Listener {
    /// Listens at `endpoint`. On Unix a socket file left by a gf that
    /// crashed is replaced. Must be called inside a tokio runtime.
    pub fn bind(endpoint: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            match std::fs::remove_file(endpoint) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let inner = tokio::net::UnixListener::bind(endpoint)?;
            Ok(Self {
                path: endpoint.to_owned(),
                inner,
            })
        }
        #[cfg(windows)]
        {
            let inner = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .create(endpoint)?;
            Ok(Self {
                path: endpoint.to_owned(),
                inner,
            })
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next well-formed event. Connections that send garbage, too
    /// much, or stall are skipped.
    pub async fn next(&mut self) -> io::Result<Envelope> {
        loop {
            if let Some(envelope) = self.read_one().await? {
                return Ok(envelope);
            }
        }
    }

    async fn read_one(&mut self) -> io::Result<Option<Envelope>> {
        use tokio::io::AsyncReadExt;
        #[cfg(unix)]
        let stream = self.inner.accept().await?.0;
        #[cfg(windows)]
        let stream = {
            self.inner.connect().await?;
            let next = tokio::net::windows::named_pipe::ServerOptions::new().create(&self.path)?;
            std::mem::replace(&mut self.inner, next)
        };
        let mut bytes = Vec::new();
        let mut limited = stream.take((MAX_EVENT + MAX_HEADER + 1) as u64);
        let read = limited.read_to_end(&mut bytes);
        let complete = matches!(tokio::time::timeout(RECEIVE_TIMEOUT, read).await, Ok(Ok(_)));
        Ok((complete && bytes.len() <= MAX_EVENT + MAX_HEADER)
            .then(|| Envelope::decode(&bytes))
            .flatten())
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(terminal: Option<&str>) -> Envelope {
        Envelope {
            provider: "claude".into(),
            terminal: terminal.map(Into::into),
            payload: br#"{"hook_event_name":"Stop"}"#.to_vec(),
        }
    }

    #[test]
    fn an_event_survives_encoding() {
        for terminal in [None, Some("t-3")] {
            let sent = event(terminal);
            assert_eq!(Envelope::decode(&sent.encode()), Some(sent));
        }
    }

    #[test]
    fn malformed_headers_are_refused() {
        for bytes in [
            &b"gf-agent/2 claude -\n{}"[..],
            b"gf-agent/1 Claude -\n{}",
            b"gf-agent/1 claude - extra\n{}",
            b"gf-agent/1 claude\n{}",
            b"gf-agent/1 claude ../x\n{}",
            b"no newline",
        ] {
            assert_eq!(
                Envelope::decode(bytes),
                None,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[tokio::test]
    async fn the_listener_receives_what_the_bridge_sends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        let sent = event(Some("t-1"));
        let to_send = sent.clone();
        let sender = std::thread::spawn(move || send(&path, &to_send));
        let got = tokio::time::timeout(Duration::from_secs(5), listener.next())
            .await
            .expect("in time")
            .expect("event");
        sender.join().expect("thread").expect("sent");
        assert_eq!(got, sent);
    }

    #[test]
    fn sending_with_nobody_listening_fails_fast() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let start = std::time::Instant::now();
        assert!(send(&path, &event(None)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    /// A pid-like number no other test or gf instance uses (pipes are global
    /// on Windows).
    fn unique_id() -> u32 {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        std::process::id()
            .wrapping_mul(1000)
            .wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}
