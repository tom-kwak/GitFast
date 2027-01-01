//! The local socket between gf and `gf-agent-hook`: a Unix domain socket on
//! macOS and Linux, a named pipe on Windows. This module is the agent
//! crates' one place for operating system differences (DEVELOPMENT.md §4-1).
//!
//! One connection carries one event: a header line with when the bridge
//! started and the payload's length, then the hook's JSON exactly as the
//! agent wrote it. The length lets gf refuse an event cut short (a bridge
//! that timed out or was killed mid-send) instead of reading what arrived
//! as all of it. The time puts events back in order: gf reads connections
//! side by side, so a large event can arrive after the small one the agent
//! sent next.
//!
//! ```text
//! gf-agent/3 <provider> <terminal or -> <sent, Unix ns> <payload bytes>\n
//! {"session_id": …}
//! ```
//!
//! `gf-agent-mcp` uses the same socket to ask gf for something ([`call`]):
//! a header with the length, a [`Call`] as JSON, and on the same connection
//! a [`Reply`] in the same form. The length ends each of them, since a pipe
//! has no way to close one direction only.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::call::{Call, Replier, Reply};

/// Where the bridge sends events; set by gf in the shells it starts.
pub const SOCKET_ENV: &str = "GF_AGENT_SOCKET";
/// Which gf shell the agent runs in; set by gf in the shells it starts.
pub const TERMINAL_ENV: &str = "GF_TERMINAL_ID";
/// Ends the provider's key of an [`Envelope`] that holds the limits of its
/// plan (`crate::limits::told_part`) and no event. A gf that does not know
/// it takes it for an unknown agent's and drops it.
pub const LIMITS: &str = "-limits";
/// Events past this size are dropped (a hook's tool output can be large).
pub const MAX_EVENT: usize = 4 << 20;
/// How long the bridge waits for gf to take the next part of an event before
/// giving up. The agent waits for its hook, so a gf that hangs must not hold
/// it up. Not for the whole event: on a busy machine a gf that reads all the
/// while can need longer for a large one, which would be cut short.
pub const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// How long sending may take in all, however steadily gf reads.
pub const SEND_LIMIT: Duration = Duration::from_millis(500);
/// The parts an event is sent in.
const PART: usize = 64 << 10;
/// How long gf waits for one connection to finish sending.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(1);

/// Version 3 added when the bridge started. Version 2 (no time) is still
/// read, from a bridge copy an older gf placed. Version 1 is refused: its
/// events cannot be told whole from cut short.
const MAGIC: &str = "gf-agent/3";
const MAGIC_V2: &str = "gf-agent/2";
/// Room for the header line on top of [`MAX_EVENT`].
const MAX_HEADER: usize = 256;

/// Before the length of a [`Call`] and of its [`Reply`].
const CALL_MAGIC: &str = "gf-agent-call/1";
/// Longest call or reply: messages, not files.
const MAX_CALL: usize = 1 << 20;
/// How long gf may take to reply. Longer than it ever should: a reply that
/// comes later would find nobody.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the agent's side waits in all.
const CALL_TIMEOUT: Duration = Duration::from_secs(8);
/// How long gf holds a connection open for its reply to be read.
const LINGER: Duration = Duration::from_secs(1);

/// What arrives on the socket.
#[derive(Debug, Clone)]
pub enum Incoming {
    /// A hook event.
    Event(Envelope),
    /// An agent waits for a reply.
    Call(Call, Replier),
}

/// One event as received from the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The provider key the hook was installed with (`claude`, `codex` …).
    pub provider: String,
    /// The gf shell the agent runs in, when it runs in one.
    pub terminal: Option<String>,
    /// When the bridge started (Unix nanoseconds); `None` from a version 2
    /// bridge.
    pub sent: Option<u64>,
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
        let provider = &self.provider;
        let length = self.payload.len();
        let mut out = match self.sent {
            Some(sent) => format!("{MAGIC} {provider} {terminal} {sent} {length}\n"),
            None => format!("{MAGIC_V2} {provider} {terminal} {length}\n"),
        }
        .into_bytes();
        out.extend_from_slice(&self.payload);
        out
    }

    /// `None` for anything that is not a well-formed, whole event.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut parts = header.split(' ');
        let timed = match parts.next()? {
            MAGIC => true,
            MAGIC_V2 => false,
            _ => return None,
        };
        let provider = parts.next()?;
        let terminal = parts.next()?;
        let sent = if timed {
            Some(number(parts.next()?)?)
        } else {
            None
        };
        let length = parts.next()?;
        if parts.next().is_some() || !Self::valid_name(provider) {
            return None;
        }
        let payload = &bytes[end + 1..];
        if usize::try_from(number(length)?).ok()? != payload.len() {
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
            sent,
            payload: payload.to_vec(),
        })
    }
}

/// Whether the bridge can run a command line of the user's for an agent: on
/// Windows gf cannot tell which shell it was written for.
pub fn runs_shell_lines() -> bool {
    cfg!(unix)
}

/// A decimal number of digits only: `parse` would also take a leading `+`.
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Now, in Unix nanoseconds, for [`Envelope::sent`].
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// A fresh endpoint for the gf process `pid`. The name ends in a random
/// part so that nobody can take it before gf does. On Unix the socket
/// lives in `dir`, which must be private to the user ([`Listener::bind`]
/// refuses one that is not); Windows pipes have their own namespace and
/// ignore it.
pub fn endpoint(dir: &Path, pid: u32) -> PathBuf {
    let nonce = nonce();
    #[cfg(unix)]
    {
        dir.join(format!("gf-{pid}-{nonce:016x}.sock"))
    }
    #[cfg(windows)]
    {
        let _ = dir;
        PathBuf::from(format!(r"\\.\pipe\gf-agent-{pid}-{nonce:016x}"))
    }
}

/// The folder in gf's data folder where each running gf writes its
/// endpoint ([`publish`]), for hooks whose environment names none or a gf
/// that is gone (`Provider::shared_server`). The bridge finds it from where
/// it is itself installed: `<data>/bin/gf-agent-hook`.
pub fn published_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-endpoints")
}

/// A running gf's endpoint file; dropping it takes the file away. gf may
/// also end without dropping it (⌘Q, a crash), so a lock beside the file
/// says whether it still runs: the system releases it with the process.
#[derive(Debug)]
pub struct Published {
    file: PathBuf,
    _lock: std::fs::File,
}

impl Drop for Published {
    fn drop(&mut self) {
        // The lock last: a file without one is of a gf that is gone.
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(lock_path(&self.file));
    }
}

fn lock_path(file: &Path) -> PathBuf {
    file.with_extension("lock")
}

/// Writes down that gf process `pid` listens at `endpoint`, and clears away
/// what gfs that are gone left.
pub fn publish(dir: &Path, pid: u32, endpoint: &Path) -> io::Result<Published> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    for file in published(dir) {
        forget_if_gone(&file);
    }
    let file = dir.join(pid.to_string());
    let lock = std::fs::File::create(lock_path(&file))?;
    lock.lock()?;
    // Whole or not at all: a bridge may read at any time.
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(endpoint.to_string_lossy().as_bytes())?;
    temp.into_temp_path().persist(&file)?;
    Ok(Published { file, _lock: lock })
}

/// The endpoint files in `dir`: those named by a process number, not a lock
/// or a file half written.
fn published(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| number(n).is_some())
        })
        .collect()
}

/// Removes endpoint file `file`, and the socket it names, if its gf no
/// longer runs. A refused connection would not tell: macOS also refuses
/// when a busy gf has too many waiting.
fn forget_if_gone(file: &Path) {
    let lock = lock_path(file);
    let gone = match std::fs::File::open(&lock) {
        Ok(lock) => lock.try_lock().is_ok(),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    };
    if !gone {
        return;
    }
    #[cfg(unix)]
    if let Ok(endpoint) = std::fs::read_to_string(file).map(PathBuf::from)
        && is_socket(&endpoint)
    {
        let _ = std::fs::remove_file(endpoint);
    }
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(lock);
}

#[cfg(unix)]
fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Sends `envelope` to every published gf except the one at `skip`, side by
/// side so the agent waits no longer than for one. It names no shell: each
/// gf finds out whether the session is in one of its own.
pub fn send_published(dir: &Path, skip: Option<&Path>, envelope: &Envelope) {
    std::thread::scope(|scope| {
        for file in published(dir) {
            let Ok(endpoint) = std::fs::read_to_string(&file).map(PathBuf::from) else {
                continue;
            };
            if skip == Some(endpoint.as_path()) {
                continue;
            }
            scope.spawn(move || {
                if send(&endpoint, envelope).is_err() {
                    forget_if_gone(&file);
                }
            });
        }
    });
}

/// Where running gfs publish their sockets, for a program gf put into its
/// data folder (`<data>/bin/gf-agent-hook`); `None` when there is no such
/// folder.
pub fn published_beside(program: &Path) -> Option<PathBuf> {
    let dir = published_dir(program.parent()?.parent()?);
    dir.is_dir().then_some(dir)
}

/// The sockets of the gfs that published theirs in `dir`.
pub fn published_endpoints(dir: &Path) -> Vec<PathBuf> {
    published(dir)
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .map(PathBuf::from)
        .collect()
}

/// 64 bits from the operating system's random source (std seeds its
/// hasher keys from it).
fn nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// Sends one event (blocking, for the bridge). Fails fast when nothing
/// listens.
pub fn send(endpoint: &Path, envelope: &Envelope) -> io::Result<()> {
    let bytes = envelope.encode();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    runtime.block_on(async {
        let end = tokio::time::Instant::now() + SEND_LIMIT;
        #[cfg(unix)]
        let mut stream = in_time(end, tokio::net::UnixStream::connect(endpoint)).await?;
        #[cfg(windows)]
        let mut stream = in_time(end, open_pipe(endpoint, false)).await?;
        // Dropping the stream marks EOF, including when the send times out.
        for part in bytes.chunks(PART) {
            // A pipe takes a part once the one before it is through.
            in_time(end, stream.write_all(part)).await?;
        }
        #[cfg(windows)]
        in_time(end, written(&stream)).await?;
        Ok(())
    })
}

/// Asks the gf at `endpoint` and waits for its reply (blocking, for
/// `gf-agent-mcp`).
///
/// # Errors
///
/// Fails when nothing listens there, or no whole reply comes in time.
pub fn call(endpoint: &Path, call: &Call) -> io::Result<Reply> {
    let bytes = framed(call)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let asked = async {
        #[cfg(unix)]
        let mut stream = tokio::net::UnixStream::connect(endpoint).await?;
        #[cfg(windows)]
        let mut stream = open_pipe(endpoint, true).await?;
        stream.write_all(&bytes).await?;
        stream.flush().await?;
        let mut stream = BufReader::new(stream);
        let header = header(&mut stream).await?;
        body(&mut stream, &header).await
    };
    runtime
        .block_on(async { tokio::time::timeout(CALL_TIMEOUT, asked).await })
        .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error))?
}

/// `value` as it goes over the socket: its length, then itself.
fn framed(value: &impl serde::Serialize) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(value)?;
    if json.len() > MAX_CALL {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "too long"));
    }
    let mut out = format!("{CALL_MAGIC} {}\n", json.len()).into_bytes();
    out.extend_from_slice(&json);
    Ok(out)
}

/// Up to the first line break, or [`MAX_HEADER`] bytes without one.
async fn header(stream: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncBufReadExt;
    let mut header = Vec::new();
    stream
        .take(MAX_HEADER as u64)
        .read_until(b'\n', &mut header)
        .await?;
    Ok(header)
}

/// How long the body after a [`CALL_MAGIC`] header is.
fn call_length(header: &[u8]) -> Option<usize> {
    let header = std::str::from_utf8(header).ok()?.strip_suffix('\n')?;
    let length = header.strip_prefix(CALL_MAGIC)?.strip_prefix(' ')?;
    usize::try_from(number(length)?)
        .ok()
        .filter(|length| *length <= MAX_CALL)
}

/// What follows `header`.
async fn body<T: serde::de::DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    header: &[u8],
) -> io::Result<T> {
    let length = call_length(header)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a call"))?;
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// One step of sending: at most [`SEND_TIMEOUT`], and not past `end`.
async fn in_time<T>(
    end: tokio::time::Instant,
    step: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    let end = end.min(tokio::time::Instant::now() + SEND_TIMEOUT);
    tokio::time::timeout_at(end, step)
        .await
        .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error))?
}

/// Waits until the pipe has taken everything written. A pipe write returns
/// as soon as it is queued (mio), and the bridge exits right after
/// sending, which would cut the queued bytes off. An empty write reports
/// busy until the queued one is done. Only for the end of an event: the
/// reader takes an empty write for the end.
#[cfg(windows)]
async fn written(stream: &tokio::net::windows::named_pipe::NamedPipeClient) -> io::Result<()> {
    loop {
        stream.writable().await?;
        match stream.try_write(&[]) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            result => return result.map(drop),
        }
    }
}

/// Opens the pipe to write to, and to read from for a call, waiting while every instance is busy: gf makes the next
/// one as soon as a connection arrives. The caller's timeout bounds the wait.
#[cfg(windows)]
async fn open_pipe(
    endpoint: &Path,
    reads: bool,
) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    /// `ERROR_PIPE_BUSY`.
    const PIPE_BUSY: i32 = 231;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new()
            .read(reads)
            .open(endpoint)
        {
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            result => return result,
        }
    }
}

/// Connections read at the same time; more wait to be accepted.
const MAX_READING: usize = 16;
/// Events received but not yet taken by [`Listener::next`].
const QUEUE: usize = 256;
/// The pause after a failed accept (out of file descriptors …) before the
/// next try.
const RETRY: Duration = Duration::from_millis(100);

/// gf's side: accepts connections and reads one event or call from each. A task
/// accepts all the time and reads each connection on its own, so one slow
/// sender never holds up the others, and a failed accept is retried
/// rather than ending the listener.
#[derive(Debug)]
pub struct Listener {
    path: PathBuf,
    received: tokio::sync::mpsc::Receiver<Incoming>,
    task: tokio::task::JoinHandle<()>,
}

impl Listener {
    /// Listens at `endpoint`. On Unix its folder must be private to the
    /// user, and a socket file left by a gf that crashed is replaced. Must
    /// be called inside a tokio runtime.
    pub fn bind(endpoint: &Path) -> io::Result<Self> {
        let accept = Accept::bind(endpoint)?;
        let (sender, received) = tokio::sync::mpsc::channel(QUEUE);
        let task = tokio::spawn(accept.run(sender));
        Ok(Self {
            path: endpoint.to_owned(),
            received,
            task,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next well-formed event or call. Connections that send garbage, too
    /// much, or stall are skipped. `None` only if the accepting task died.
    pub async fn next(&mut self) -> Option<Incoming> {
        self.received.recv().await
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The accepting end, owned by the listener's task.
struct Accept {
    #[cfg(unix)]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    path: PathBuf,
    /// The pipe instance the next client connects to.
    #[cfg(windows)]
    inner: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl Accept {
    fn bind(endpoint: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let dir = endpoint
                .parent()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
            private_dir(dir)?;
            match std::fs::remove_file(endpoint) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            Ok(Self {
                inner: tokio::net::UnixListener::bind(endpoint)?,
            })
        }
        #[cfg(windows)]
        {
            // Fails when the name is taken, so nobody else's pipe is used.
            let inner = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .create(endpoint)?;
            Ok(Self {
                path: endpoint.to_owned(),
                inner,
            })
        }
    }

    async fn run(mut self, received: tokio::sync::mpsc::Sender<Incoming>) {
        let reading = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_READING));
        loop {
            let Ok(permit) = reading.clone().acquire_owned().await else {
                return;
            };
            if received.is_closed() {
                return;
            }
            match self.accept().await {
                Ok(stream) => {
                    let received = received.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        serve(stream, &received).await;
                    });
                }
                // Out of file descriptors and the like: they come back.
                Err(_) => tokio::time::sleep(RETRY).await,
            }
        }
    }

    #[cfg(unix)]
    async fn accept(&mut self) -> io::Result<tokio::net::UnixStream> {
        Ok(self.inner.accept().await?.0)
    }

    /// Hands out the connected instance and leaves a new one waiting. A
    /// broken instance is replaced too.
    #[cfg(windows)]
    async fn accept(&mut self) -> io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
        use tokio::net::windows::named_pipe::ServerOptions;
        if let Err(e) = self.inner.connect().await {
            if let Ok(fresh) = ServerOptions::new().create(&self.path) {
                self.inner = fresh;
            }
            return Err(e);
        }
        let next = ServerOptions::new().create(&self.path)?;
        Ok(std::mem::replace(&mut self.inner, next))
    }
}

/// Makes `dir` if needed and closes it to everyone but the user: whoever
/// can reach the socket can feed gf events. A folder the user does not own
/// cannot be closed, and is refused.
#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a folder", dir.display()),
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} cannot be made private: {e}", dir.display()),
            )
        })?;
    }
    Ok(())
}

/// Takes in what one connection sends, and replies to a call. Garbage, too
/// much, or a stall is dropped.
async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    received: &tokio::sync::mpsc::Sender<Incoming>,
) {
    let mut stream = BufReader::new(stream);
    let read = tokio::time::timeout(RECEIVE_TIMEOUT, read(&mut stream)).await;
    match read.ok().flatten() {
        Some(Read::Event(envelope)) => {
            let _ = received.send(Incoming::Event(envelope)).await;
        }
        Some(Read::Call(call)) => {
            let (replier, reply) = Replier::new();
            if received.send(Incoming::Call(call, replier)).await.is_err() {
                return;
            }
            let Ok(Ok(reply)) = tokio::time::timeout(REPLY_TIMEOUT, reply).await else {
                return;
            };
            let Ok(bytes) = framed(&reply) else { return };
            // The other side closes once it has the reply: closing a pipe
            // before that could take the rest of it away.
            let sent = async {
                stream.write_all(&bytes).await?;
                stream.flush().await?;
                stream.read(&mut [0]).await
            };
            let _ = tokio::time::timeout(LINGER, sent).await;
        }
        None => {}
    }
}

enum Read {
    Event(Envelope),
    Call(Call),
}

/// `None` for garbage or too much.
async fn read(stream: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Option<Read> {
    let mut bytes = header(stream).await.ok()?;
    if bytes.starts_with(CALL_MAGIC.as_bytes()) {
        return body(stream, &bytes).await.ok().map(Read::Call);
    }
    let mut limited = stream.take((MAX_EVENT + 1) as u64);
    limited.read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > MAX_EVENT + MAX_HEADER {
        return None;
    }
    Envelope::decode(&bytes).map(Read::Event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(terminal: Option<&str>) -> Envelope {
        Envelope {
            provider: "claude".into(),
            terminal: terminal.map(Into::into),
            sent: Some(1_700_000_000_000_000_000),
            payload: br#"{"hook_event_name":"Stop"}"#.to_vec(),
        }
    }

    fn envelope(incoming: Incoming) -> Envelope {
        match incoming {
            Incoming::Event(envelope) => envelope,
            Incoming::Call(call, _) => panic!("{call:?}"),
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
            &b"gf-agent/1 claude -\n{}"[..],
            b"gf-agent/4 claude - 1 2\n{}",
            b"gf-agent/3 claude - 2\n{}",
            b"gf-agent/3 claude - +1 2\n{}",
            b"gf-agent/3 claude - 1 2 3\n{}",
            b"gf-agent/2 Claude - 2\n{}",
            b"gf-agent/2 claude - 2 extra\n{}",
            b"gf-agent/2 claude -\n{}",
            b"gf-agent/2 claude 2\n{}",
            b"gf-agent/2 claude ../x 2\n{}",
            b"gf-agent/2 claude - +2\n{}",
            b"gf-agent/2 claude - x\n{}",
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

    #[test]
    fn an_event_from_an_older_bridge_is_read_without_its_time() {
        let mut sent = event(Some("t-3"));
        sent.sent = None;
        let bytes = sent.encode();
        assert!(bytes.starts_with(b"gf-agent/2 claude t-3 "));
        assert_eq!(Envelope::decode(&bytes), Some(sent));
    }

    #[test]
    fn an_event_cut_short_or_padded_is_refused() {
        let whole = event(None).encode();
        assert!(Envelope::decode(&whole).is_some());
        assert_eq!(Envelope::decode(&whole[..whole.len() - 1]), None);
        let mut padded = whole.clone();
        padded.push(b' ');
        assert_eq!(Envelope::decode(&padded), None);
    }

    /// The bridge exits as soon as `send` returns, so `send` must return
    /// only once the event is on its way whole (Windows pipes queue writes).
    #[tokio::test]
    async fn a_large_event_arrives_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        let mut sent = event(Some("t-4"));
        sent.payload.resize(1 << 20, b' ');
        let to_send = sent.clone();
        let sender = std::thread::spawn(move || send(&path, &to_send));
        let got = tokio::time::timeout(Duration::from_secs(5), listener.next())
            .await
            .expect("in time")
            .map(envelope)
            .expect("event");
        sender.join().expect("thread").expect("sent");
        assert_eq!(got, sent);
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
            .map(envelope)
            .expect("event");
        sender.join().expect("thread").expect("sent");
        assert_eq!(got, sent);
    }

    #[tokio::test]
    async fn a_stalled_sender_does_not_hold_up_the_next() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        // Connects and never finishes (as a hook killed mid-send).
        #[cfg(unix)]
        let stalled = tokio::net::UnixStream::connect(&path).await.expect("stall");
        #[cfg(windows)]
        let stalled = open_pipe(&path, false).await.expect("stall");
        let sent = event(Some("t-2"));
        let to_send = sent.clone();
        let sender = std::thread::spawn(move || send(&path, &to_send));
        // Well before the stalled connection's receive timeout.
        let got = tokio::time::timeout(RECEIVE_TIMEOUT / 2, listener.next())
            .await
            .expect("not held up by the stalled connection")
            .map(envelope)
            .expect("event");
        sender.join().expect("thread").expect("sent");
        assert_eq!(got, sent);
        drop(stalled);
    }

    #[tokio::test]
    async fn many_senders_at_once_all_arrive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        let senders: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || send(&path, &event(Some(&format!("t-{i}")))))
            })
            .collect();
        let mut got = Vec::new();
        for _ in 0..8 {
            let envelope = tokio::time::timeout(Duration::from_secs(5), listener.next())
                .await
                .expect("in time")
                .map(envelope)
                .expect("event");
            got.push(envelope.terminal.expect("terminal"));
        }
        for sender in senders {
            sender.join().expect("thread").expect("sent");
        }
        got.sort();
        let want: Vec<_> = (0..8).map(|i| format!("t-{i}")).collect();
        assert_eq!(got, want);
    }

    fn a_call(text: &str) -> Call {
        use crate::call::{Caller, Tool};
        Call {
            caller: Caller {
                provider: "claude".into(),
                terminal: Some("3".into()),
                session: None,
                call: None,
                subagent: false,
            },
            tool: Tool::SendMessage {
                to: "codex@main".into(),
                text: text.into(),
                reply_to: None,
                interrupt: false,
            },
        }
    }

    #[tokio::test]
    async fn a_call_is_answered_on_its_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        // Larger than a socket takes at once, both ways.
        let asked = a_call(&"결".repeat(100_000));
        let to_send = asked.clone();
        let caller = std::thread::spawn(move || call(&path, &to_send));
        let got = tokio::time::timeout(Duration::from_secs(5), listener.next()).await;
        let Ok(Some(Incoming::Call(got, replier))) = got else {
            panic!("no call: {got:?}");
        };
        assert_eq!(got, asked);
        let reply = Reply::Done("a".repeat(500_000));
        replier.clone().reply(reply.clone());
        replier.reply(Reply::NotHere);
        while !caller.is_finished() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let answered = caller.join().expect("thread").expect("a reply");
        assert_eq!(answered, reply, "the first one counts");
    }

    #[tokio::test]
    async fn a_call_nobody_answers_ends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Listener::bind(&path).expect("bind");
        let caller = std::thread::spawn(move || call(&path, &a_call("hi")));
        drop(listener.next().await.expect("a call"));
        while !caller.is_finished() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(caller.join().expect("thread").is_err());
    }

    #[test]
    fn a_call_says_how_long_it_is() {
        let framed = framed(&a_call("hi")).expect("framed");
        let end = framed.iter().position(|b| *b == b'\n').expect("a header");
        assert_eq!(call_length(&framed[..=end]), Some(framed.len() - end - 1));
        for header in [
            "gf-agent-call/1 12",
            "gf-agent-call/2 12\n",
            "gf-agent-call/1 +12\n",
            "gf-agent-call/1 12 1\n",
            "gf-agent-call/1 99999999\n",
        ] {
            assert_eq!(call_length(header.as_bytes()), None, "{header}");
        }
    }

    #[test]
    fn endpoints_are_not_predictable() {
        let dir = Path::new("/run/user/1000");
        assert_ne!(endpoint(dir, 7), endpoint(dir, 7));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_socket_folder_is_closed_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let mode = |path: &Path| {
            std::fs::metadata(path)
                .expect("folder")
                .permissions()
                .mode()
        };
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("open up");
        let _open = Listener::bind(&endpoint(dir.path(), unique_id())).expect("bind");
        assert_eq!(mode(dir.path()) & 0o777, 0o700);
        let made = dir.path().join("run");
        let _made = Listener::bind(&endpoint(&made, unique_id())).expect("bind");
        assert_eq!(mode(&made) & 0o777, 0o700);
    }

    #[test]
    fn sending_with_nobody_listening_fails_fast() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let start = std::time::Instant::now();
        assert!(send(&path, &event(None)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn sending_times_out_when_the_listener_never_reads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        // Holds the endpoint but never accepts (a gf that hangs).
        let listener = Accept::bind(&path).expect("bind");
        let mut sent = event(None);
        sent.payload.resize(MAX_EVENT, b' ');
        let sender = std::thread::spawn(move || send(&path, &sent));
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            while !sender.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        drop(listener);
        result.expect("sending must stop even while the listener is open");
        let error = sender.join().expect("thread").expect_err("send timed out");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    /// Sends an event of `size` bytes to a gf that takes a [`PART`] of it,
    /// pauses, and goes on. Returns what the send came to, how long it took
    /// and whether all of the event arrived.
    async fn send_to_a_slow_reader(
        size: usize,
        pause: Duration,
    ) -> (io::Result<()>, Duration, bool) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = endpoint(dir.path(), unique_id());
        let mut listener = Accept::bind(&path).expect("bind");
        let mut sent = event(None);
        sent.payload.resize(size, b' ');
        let want = sent.encode();
        let sender = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            (send(&path, &sent), start.elapsed())
        });
        let mut stream = listener.accept().await.expect("accept");
        let mut got = Vec::new();
        while got.len() < want.len() {
            let left = PART.min(want.len() - got.len()) as u64;
            // As gf does, it gives up on a sender gone quiet. On Windows a
            // send that timed out leaves its last write pending, which holds
            // the pipe open until the process ends: the bridge's ends at
            // once, this one does not, so the end never comes.
            let mut part = (&mut stream).take(left);
            match tokio::time::timeout(RECEIVE_TIMEOUT, part.read_to_end(&mut got)).await {
                Ok(Ok(n)) if n > 0 => tokio::time::sleep(pause).await,
                _ => break,
            }
        }
        let (result, took) = sender.join().expect("thread");
        (result, took, got == want)
    }

    #[tokio::test]
    async fn a_large_event_is_not_cut_short_while_gf_keeps_reading() {
        let pause = Duration::from_millis(5);
        let (result, took, whole) = send_to_a_slow_reader(1 << 20, pause).await;
        assert!(took > SEND_TIMEOUT, "too fast to tell: {took:?}");
        result.expect("sent");
        assert!(whole);
    }

    #[tokio::test]
    async fn a_gf_that_reads_too_slowly_does_not_hold_up_the_agent() {
        let pause = Duration::from_millis(20);
        let (result, took, whole) = send_to_a_slow_reader(MAX_EVENT, pause).await;
        assert_eq!(
            result.expect_err("given up").kind(),
            io::ErrorKind::TimedOut
        );
        assert!(took < SEND_LIMIT * 2, "{took:?}");
        assert!(!whole);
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
