//! Local IPC between `parla mcp` shims (and a second Parla instance) and the
//! running app (spec 8a Transports, section 3 Platform layer "Local IPC").
//!
//! One owner-only endpoint: a Unix socket in a `0700` run dir, or a per-user
//! named pipe on Windows. Every connection starts with one JSON line each way
//! (the handshake) before any MCP byte. All `cfg` lives in `platform/`.

use std::{
    io,
    path::Path,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use serde::Deserialize;
use store::AuditOutcome;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

use crate::{
    audit::{Auditor, ClientInfo},
    limits::ClientId,
};

pub mod platform;

/// Live connections served at once, handshake included. The next one gets `busy`.
pub const MAX_CONNECTIONS: usize = 8;
/// The hello line, newline included, never exceeds this.
const MAX_HELLO: usize = 256;
/// A peer has this long to send its hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);
/// A client waits this long for the server's answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION: u32 = 1;
/// Refused peers add at most one audit row per this long.
const DENIED_ROW_EVERY: Duration = Duration::from_secs(60);
/// Refused peers add at most this many audit rows per listener: rows are pruned
/// only at the next start, so a rate alone would not bound a long-running app.
const MAX_DENIED_ROWS: u32 = 1_000;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    /// The run dir is a symlink, not ours, group/other accessible, or the path
    /// holds something that is not our socket.
    #[error("the socket directory is not private to this user")]
    UnsafeDir,
    /// Another instance is already listening.
    #[error("another Parla instance is already listening")]
    InUse,
    #[error("the socket path is too long for this platform")]
    PathTooLong,
    /// Nothing listens at the path.
    #[error("no Parla instance is listening")]
    NotFound,
    /// The endpoint exists but refused the connection.
    #[error("the connection was refused")]
    Refused,
    /// The app is running with MCP turned off.
    #[error("MCP is off")]
    McpOff,
    /// The connection cap was reached.
    #[error("too many connections")]
    Busy,
    /// The app speaks another protocol version.
    #[error("unsupported IPC version")]
    Version,
    /// The peer sent something that is not the handshake.
    #[error("invalid IPC handshake")]
    Protocol,
    #[error("IPC error: {0}")]
    Io(io::Error),
}

impl From<io::Error> for IpcError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => IpcError::NotFound,
            io::ErrorKind::ConnectionRefused => IpcError::Refused,
            _ => IpcError::Io(e),
        }
    }
}

/// What the app is handed for a connection that passed the handshake.
pub enum Accepted {
    /// An MCP session: serve it with `ParlaServer::serve`.
    Mcp {
        stream: IpcStream,
        /// The peer process (the shim, not the MCP client behind it).
        peer_pid: Option<u32>,
    },
    /// A second instance asks the running one to show its window.
    Show,
}

/// A connected, authenticated byte stream. Server-side streams end (reads see
/// EOF, writes fail) when the server shuts down.
pub struct IpcStream {
    inner: platform::Stream,
    cancel: Option<Pin<Box<WaitForCancellationFutureOwned>>>,
    _slot: Option<Slot>,
}

impl IpcStream {
    fn client(inner: platform::Stream) -> IpcStream {
        IpcStream {
            inner,
            cancel: None,
            _slot: None,
        }
    }

    fn cancelled(&mut self, cx: &mut Context<'_>) -> bool {
        self.cancel
            .as_mut()
            .is_some_and(|c| c.as_mut().poll(cx).is_ready())
    }
}

impl AsyncRead for IpcStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.cancelled(cx) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.cancelled(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut this.inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// One of the `MAX_CONNECTIONS` slots; frees itself on drop.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Deserialize)]
struct Hello {
    parla_ipc: u32,
    op: String,
}

/// Reads one `\n`-terminated line of at most `max` bytes, byte by byte so
/// nothing after the newline is consumed (MCP bytes follow the handshake).
async fn read_line<S: AsyncRead + Unpin>(s: &mut S, max: usize) -> Result<Vec<u8>, IpcError> {
    let mut line = Vec::with_capacity(64);
    loop {
        let mut b = [0u8; 1];
        if s.read(&mut b).await? == 0 {
            return Err(IpcError::Protocol);
        }
        if b[0] == b'\n' {
            return Ok(line);
        }
        line.push(b[0]);
        if line.len() >= max {
            return Err(IpcError::Protocol);
        }
    }
}

fn answer(error: Option<&str>) -> Vec<u8> {
    match error {
        None => b"{\"ok\":true}\n".to_vec(),
        Some(code) => format!("{{\"ok\":false,\"error\":\"{code}\"}}\n").into_bytes(),
    }
}

/// Records a peer that is not the owner. Content-free: no peer name, only the
/// pid the platform reported.
pub fn audit_denied_peer(auditor: &Auditor, peer_pid: Option<u32>) {
    let client = ClientInfo {
        id: ClientId(0),
        name: Arc::from("unknown"),
        key_name: Arc::from("unknown"),
        peer_pid,
    };
    auditor
        .start(&client, "connect")
        .finish(AuditOutcome::Denied, Some("peer_uid"));
}

/// Keeps refused peers, which anyone can repeat, from filling the audit log.
#[derive(Default)]
struct DeniedRows {
    last: Option<Instant>,
    written: u32,
}

impl DeniedRows {
    /// Whether a refusal at `now` gets a row; counts it when it does.
    fn admit(&mut self, now: Instant) -> bool {
        if self.written >= MAX_DENIED_ROWS
            || self
                .last
                .is_some_and(|t| now.duration_since(t) < DENIED_ROW_EVERY)
        {
            return false;
        }
        self.last = Some(now);
        self.written += 1;
        true
    }
}

type Gate = Arc<dyn Fn() -> bool + Send + Sync>;
type AuditorSource = Arc<dyn Fn() -> Option<Auditor> + Send + Sync>;

/// The listener, bound but not yet accepting.
pub struct IpcServer {
    listener: platform::Listener,
    gate: Gate,
    auditor: AuditorSource,
    #[cfg(feature = "test-support")]
    path: std::path::PathBuf,
}

impl IpcServer {
    /// Creates the endpoint with owner-only access. See `platform` for the
    /// per-OS checks; fails with `UnsafeDir`, `InUse` or `PathTooLong`.
    pub fn bind(path: &Path) -> Result<IpcServer, IpcError> {
        Ok(IpcServer {
            listener: platform::Listener::bind(path)?,
            gate: Arc::new(|| true),
            auditor: Arc::new(|| None),
            #[cfg(feature = "test-support")]
            path: path.to_path_buf(),
        })
    }

    /// `op mcp` answers `mcp_off` while the gate returns false (the app's
    /// `mcp.enabled` setting). Defaults to always on.
    pub fn with_mcp_gate(mut self, gate: Gate) -> IpcServer {
        self.gate = gate;
        self
    }

    /// Where refused peers are recorded, asked at each refusal: the app binds
    /// the listener before it has an auditor. `None` records nothing, the
    /// default.
    pub fn with_auditor(mut self, auditor: AuditorSource) -> IpcServer {
        self.auditor = auditor;
        self
    }

    /// Accepts until [`IpcHandle::shutdown`]. Needs a Tokio runtime.
    pub fn run(self, accept: impl Fn(Accepted) + Send + Sync + 'static) -> IpcHandle {
        let token = CancellationToken::new();
        let accept: Arc<dyn Fn(Accepted) + Send + Sync> = Arc::new(accept);
        let live = Arc::new(AtomicUsize::new(0));
        let IpcServer {
            mut listener,
            gate,
            auditor,
            #[cfg(feature = "test-support")]
            path,
        } = self;
        let t = token.clone();
        tokio::spawn(async move {
            let mut denied = DeniedRows::default();
            loop {
                let next = tokio::select! {
                    () = t.cancelled() => break,
                    r = listener.accept() => r,
                };
                let (stream, peer) = match next {
                    Ok(x) => x,
                    Err(e) => {
                        tracing::warn!("mcp ipc accept failed: {e}");
                        // Back off so a persistent error (no fds) cannot spin.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                #[cfg(feature = "test-support")]
                let peer = platform::Peer {
                    allowed: peer.allowed && !crate::test_support::peers_refused(&path),
                    ..peer
                };
                if !peer.allowed {
                    tracing::warn!("peer uid mismatch");
                    if let Some(a) = auditor()
                        && denied.admit(Instant::now())
                    {
                        audit_denied_peer(&a, peer.pid);
                    }
                    continue;
                }
                let slot = Slot(live.clone());
                let over = live.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS;
                let conn = Conn {
                    stream,
                    pid: peer.pid,
                    slot,
                    over,
                    gate: gate.clone(),
                    accept: accept.clone(),
                    cancel: t.child_token(),
                };
                tokio::spawn(conn.run());
            }
            listener.close();
        });
        IpcHandle { token }
    }
}

struct Conn {
    stream: platform::Stream,
    pid: Option<u32>,
    slot: Slot,
    over: bool,
    gate: Gate,
    accept: Arc<dyn Fn(Accepted) + Send + Sync>,
    cancel: CancellationToken,
}

impl Conn {
    async fn run(self) {
        let cancel = self.cancel.clone();
        tokio::select! {
            () = cancel.cancelled() => {}
            () = self.handle() => {}
        }
    }

    async fn handle(mut self) {
        let hello =
            tokio::time::timeout(HELLO_TIMEOUT, read_line(&mut self.stream, MAX_HELLO)).await;
        let Ok(Ok(line)) = hello else {
            return;
        };
        let Ok(hello) = serde_json::from_slice::<Hello>(&line) else {
            return;
        };
        let refusal = if hello.parla_ipc != VERSION || !matches!(hello.op.as_str(), "mcp" | "show")
        {
            Some("version")
        } else if self.over {
            Some("busy")
        } else if hello.op == "mcp" && !(self.gate)() {
            Some("mcp_off")
        } else {
            None
        };
        if self.stream.write_all(&answer(refusal)).await.is_err()
            || self.stream.flush().await.is_err()
            || refusal.is_some()
        {
            return;
        }
        if hello.op == "show" {
            (self.accept)(Accepted::Show);
            return;
        }
        let stream = IpcStream {
            inner: self.stream,
            cancel: Some(Box::pin(self.cancel.cancelled_owned())),
            _slot: Some(self.slot),
        };
        (self.accept)(Accepted::Mcp {
            stream,
            peer_pid: self.pid,
        });
    }
}

/// Stops the listener and every live connection.
#[derive(Clone)]
pub struct IpcHandle {
    token: CancellationToken,
}

impl IpcHandle {
    /// Closes the listener and ends every connection; idempotent.
    pub fn shutdown(&self) {
        self.token.cancel();
    }
}

/// Connects without the handshake. For tests of the server's input handling.
#[doc(hidden)]
pub async fn connect_raw(path: &Path) -> Result<IpcStream, IpcError> {
    Ok(IpcStream::client(platform::connect(path).await?))
}

/// Connects and performs the handshake for `op` (`"mcp"` or `"show"`).
pub async fn connect(path: &Path, op: &str) -> Result<IpcStream, IpcError> {
    let mut stream = platform::connect(path).await?;
    let hello = format!("{{\"parla_ipc\":{VERSION},\"op\":\"{op}\"}}\n");
    stream.write_all(hello.as_bytes()).await?;
    stream.flush().await?;
    let line = tokio::time::timeout(REPLY_TIMEOUT, read_line(&mut stream, MAX_HELLO))
        .await
        .map_err(|_| IpcError::Protocol)??;
    #[derive(Deserialize)]
    struct Reply {
        ok: bool,
        error: Option<String>,
    }
    let reply: Reply = serde_json::from_slice(&line).map_err(|_| IpcError::Protocol)?;
    if reply.ok {
        return Ok(IpcStream::client(stream));
    }
    Err(match reply.error.as_deref() {
        Some("mcp_off") => IpcError::McpOff,
        Some("busy") => IpcError::Busy,
        Some("version") => IpcError::Version,
        _ => IpcError::Protocol,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_peers_get_one_row_per_interval() {
        let mut d = DeniedRows::default();
        let t = Instant::now();
        assert!(d.admit(t), "the first refusal is recorded at once");
        assert!(!d.admit(t));
        assert!(!d.admit(t + DENIED_ROW_EVERY - Duration::from_millis(1)));
        assert!(d.admit(t + DENIED_ROW_EVERY));
        assert!(!d.admit(t + DENIED_ROW_EVERY));
    }

    #[test]
    fn refused_peers_stop_adding_rows_at_the_cap() {
        let mut d = DeniedRows::default();
        let t = Instant::now();
        let rows = (0..MAX_DENIED_ROWS * 2)
            .filter(|i| d.admit(t + DENIED_ROW_EVERY * *i))
            .count();
        assert_eq!(rows, MAX_DENIED_ROWS as usize);
    }
}
