//! WebTransport over QUIC (spec 8.6.4): the primary transport. One UDP
//! port; media on one-way streams (one packet each) and small packets as
//! datagrams, as upstream does. The certificate comes from files the
//! operator gives, read again when they change.
//!
//! Before its ticket is spent a connection is held small: its address is
//! validated first (a QUIC retry), one address and the listener as a whole
//! have a bounded number of such connections, the connection's flow-control
//! window is a few KiB, and only its first one-way stream is read, as a
//! ticket of bounded length. The rest opens up once the ticket is spent.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::sync::{mpsc, oneshot, watch};
use web_transport_quinn::{Request, Session, crypto, quinn};

use super::hub::{Relay, WtConfig};
use super::wire::{Inbound, WRITE_WAIT, Wire, serve};

/// One-way streams a client may have open at once (a bound on what one
/// session can make the server hold).
const MAX_UNI_STREAMS: u32 = 16;
/// Packets a session's readers may have waiting for the loop.
const INBOUND: usize = 32;
/// The longest first stream read as a ticket, bytes (a ticket is 43).
const TICKET_BYTES: usize = 256;
/// Connections whose ticket is not yet spent, from one address.
pub const PENDING_PER_ADDRESS: usize = 8;
/// Connections whose ticket is not yet spent, in all.
pub const PENDING_TOTAL: usize = 256;
/// What a connection may have in flight before its ticket is spent, bytes.
const PENDING_WINDOW: u32 = 64 * 1024;
/// Datagrams a connection may have waiting to be read, bytes.
const DATAGRAM_BUFFER: usize = 128 * 1024;
/// How long the QUIC and HTTP/3 handshakes may take.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);

fn load(cert: &Path, key: &Path, max_packet: usize) -> Result<quinn::ServerConfig, String> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| format!("{}: {e}", cert.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{}: no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let provider = crypto::default_provider().map_err(|e| e.to_string())?;
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| e.to_string())?;
    tls.alpn_protocols = vec![web_transport_quinn::ALPN.as_bytes().to_vec()];
    let quic = crypto::QuicServerConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = crypto::server_config(Arc::new(quic)).map_err(|e| e.to_string())?;
    let mut transport = quinn::TransportConfig::default();
    transport.max_concurrent_uni_streams(MAX_UNI_STREAMS.into());
    // The HTTP/3 request that opens the session is the only bidirectional stream.
    transport.max_concurrent_bidi_streams(2u32.into());
    // One stream holds one packet; the connection as a whole holds little
    // until its ticket is spent (raised in `admitted`).
    transport.stream_receive_window(quinn::VarInt::from_u32(window(max_packet, 1)));
    transport.receive_window(quinn::VarInt::from_u32(PENDING_WINDOW));
    transport.datagram_receive_buffer_size(Some(DATAGRAM_BUFFER));
    cfg.transport_config(Arc::new(transport));
    Ok(cfg)
}

/// `packets` packets of `max_packet` bytes and a little room, as a window.
fn window(max_packet: usize, packets: usize) -> u32 {
    u32::try_from(max_packet.saturating_mul(packets) + 64 * 1024).unwrap_or(u32::MAX)
}

fn stamp(cert: &Path, key: &Path) -> (Option<SystemTime>, Option<SystemTime>) {
    let m = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    (m(cert), m(key))
}

/// The connections whose ticket is not spent yet, counted per address.
#[derive(Default)]
struct Gate(Mutex<(usize, HashMap<String, usize>)>);

/// A place among the waiting connections; given back when dropped.
struct Permit {
    gate: Arc<Gate>,
    addr: String,
}

impl Gate {
    fn enter(self: &Arc<Self>, addr: &str) -> Option<Permit> {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let (total, by) = &mut *g;
        let n = by.get(addr).copied().unwrap_or(0);
        if *total >= PENDING_TOTAL || n >= PENDING_PER_ADDRESS {
            return None;
        }
        *total += 1;
        by.insert(addr.to_owned(), n + 1);
        Some(Permit {
            gate: self.clone(),
            addr: addr.to_owned(),
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut g = self.gate.0.lock().unwrap_or_else(|p| p.into_inner());
        let (total, by) = &mut *g;
        *total = total.saturating_sub(1);
        if let Some(n) = by.get_mut(&self.addr) {
            *n -= 1;
            if *n == 0 {
                by.remove(&self.addr);
            }
        }
    }
}

/// Binds the listener. The relay then serves it from a task of its own.
/// Returns the bound address.
pub fn start(relay: &Arc<Relay>, cfg: &WtConfig) -> Result<std::net::SocketAddr, String> {
    let max = relay.config().max_packet_bytes;
    let config = load(&cfg.cert_file, &cfg.key_file, max)?;
    let socket =
        std::net::UdpSocket::bind(cfg.listen).map_err(|e| format!("{}: {e}", cfg.listen))?;
    let endpoint = quinn::Endpoint::new(
        crypto::endpoint_config().map_err(|e| e.to_string())?,
        Some(config),
        socket,
        quinn::default_runtime().ok_or("no async runtime")?,
    )
    .map_err(|e| e.to_string())?;
    let addr = endpoint.local_addr().map_err(|e| e.to_string())?;
    relay.set_wt_port(addr.port());
    let relay = relay.clone();
    let (cert, key) = (cfg.cert_file.clone(), cfg.key_file.clone());
    tokio::spawn(async move {
        let mut seen = stamp(&cert, &key);
        let gate = Arc::new(Gate::default());
        while let Some(incoming) = endpoint.accept().await {
            // The certificate is checked when someone connects, never on a
            // timer: a changed file is used from the next connection on.
            let now = stamp(&cert, &key);
            if now != seen {
                seen = now;
                if let Ok(c) = load(&cert, &key, max) {
                    endpoint.set_server_config(Some(c));
                }
            }
            // The address must answer a retry before anything is held for it.
            if !incoming.remote_address_validated() && incoming.may_retry() {
                if let Err(e) = incoming.retry() {
                    e.into_incoming().ignore();
                }
                continue;
            }
            let from = server_base::net::client_key(incoming.remote_address().ip());
            let Some(permit) = gate.enter(&from) else {
                incoming.refuse();
                continue;
            };
            let relay = relay.clone();
            tokio::spawn(async move {
                let req = tokio::time::timeout(HANDSHAKE_WAIT, async {
                    let conn = incoming.accept().ok()?.await.ok()?;
                    Request::accept(conn).await.ok()
                })
                .await
                .ok()
                .flatten();
                if let Some(req) = req {
                    session(relay, req, from, permit).await;
                }
            });
        }
    });
    Ok(addr)
}

async fn session(relay: Arc<Relay>, req: Request, from: String, permit: Permit) {
    let url = req.url.clone();
    let mut parts = url.path().trim_matches('/').split('/');
    let (Some("v1"), Some("media"), Some(call), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        let _ = req
            .reject(web_transport_quinn::http::StatusCode::NOT_FOUND)
            .await;
        return;
    };
    let call = call.to_owned();
    let ticket = url
        .query_pairs()
        .find(|(k, _)| k == "ticket")
        .map(|(_, v)| v.into_owned());
    let Ok(session) = req.ok().await else {
        return;
    };
    let max = relay.config().max_packet_bytes;
    let wire = WtWire::new(session, max, ticket.is_some(), permit);
    serve(&relay, None, &call, wire, ticket, Some(from)).await;
}

struct WtWire {
    session: Session,
    max: usize,
    /// One-way streams and datagrams have a queue each, so the ticket is read
    /// only from the first stream and a datagram cannot take its place.
    streams: mpsc::Receiver<Inbound>,
    datagrams: mpsc::Receiver<Bytes>,
    /// The first stream, read as a ticket (absent when the address had one).
    ticket: Option<oneshot::Receiver<Inbound>>,
    /// False until the ticket is spent: nothing but the first stream is
    /// accepted before that.
    live: watch::Sender<bool>,
    /// True until the ticket is spent: datagrams are dropped.
    dropping: Arc<AtomicBool>,
    /// The place among the waiting connections, until admitted.
    permit: Option<Permit>,
}

impl WtWire {
    fn new(session: Session, max: usize, url_ticket: bool, permit: Permit) -> Self {
        let (live, live_rx) = watch::channel(false);
        let (streams_tx, streams) = mpsc::channel(INBOUND);
        let (datagrams_tx, datagrams) = mpsc::channel(INBOUND);
        let (ticket_tx, ticket_rx) = oneshot::channel();
        let s = session.clone();
        let mut gate = live_rx;
        tokio::spawn(async move {
            if !url_ticket {
                let first = tokio::select! {
                    st = s.accept_uni() => Some(st),
                    _ = gate.wait_for(|v| *v) => None,
                };
                match first {
                    Some(Ok(mut st)) => {
                        let item = match st.read_to_end(TICKET_BYTES).await {
                            Ok(b) => Inbound::Packet(Bytes::from(b)),
                            Err(_) => Inbound::TooLarge,
                        };
                        let _ = ticket_tx.send(item);
                    }
                    // The connection is gone: so is the wait for its ticket.
                    Some(Err(_)) => return,
                    None => {}
                }
            }
            // Nothing else is accepted until the ticket is spent.
            if gate.wait_for(|v| *v).await.is_err() {
                return;
            }
            while let Ok(mut stream) = s.accept_uni().await {
                let t = streams_tx.clone();
                tokio::spawn(async move {
                    let item = match stream.read_to_end(max).await {
                        Ok(b) => Inbound::Packet(Bytes::from(b)),
                        Err(_) => Inbound::TooLarge,
                    };
                    let _ = t.send(item).await;
                });
            }
        });
        let s = session.clone();
        let dropping = Arc::new(AtomicBool::new(true));
        let drop_flag = dropping.clone();
        tokio::spawn(async move {
            while let Ok(d) = s.read_datagram().await {
                // Nothing to charge it to before the ticket is spent.
                if drop_flag.load(Ordering::Relaxed) {
                    continue;
                }
                if datagrams_tx.send(d).await.is_err() {
                    break;
                }
            }
        });
        Self {
            session,
            max,
            streams,
            datagrams,
            ticket: (!url_ticket).then_some(ticket_rx),
            live,
            dropping,
            permit: Some(permit),
        }
    }
}

impl Wire for WtWire {
    async fn ticket(&mut self) -> Option<Bytes> {
        match self.ticket.take()?.await.ok()? {
            Inbound::Packet(b) => Some(b),
            Inbound::TooLarge => None,
        }
    }

    async fn recv(&mut self) -> Option<Inbound> {
        tokio::select! {
            item = self.streams.recv() => item,
            item = self.datagrams.recv() => item.map(Inbound::Packet),
        }
    }

    async fn send(&mut self, packet: Bytes) -> bool {
        let s = &self.session;
        let write = async {
            let mut stream = s.open_uni().await.ok()?;
            stream.write_all(&packet).await.ok()?;
            stream.finish().ok()
        };
        matches!(tokio::time::timeout(WRITE_WAIT, write).await, Ok(Some(())))
    }

    async fn close(&mut self, code: u16) {
        self.session.close(u32::from(code), b"");
    }

    fn admitted(&mut self) {
        self.permit = None;
        self.session
            .set_receive_window(quinn::VarInt::from_u32(window(self.max, 2)));
        self.dropping.store(false, Ordering::Relaxed);
        self.live.send_replace(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dual-stack listener shows IPv4 peers in their mapped IPv6 form; each
    /// still has its own places at the gate, under the key the accept loop uses.
    #[test]
    fn mapped_ipv4_peers_do_not_share_places_at_the_gate() {
        let gate = Arc::new(Gate::default());
        let key = |s: &str| server_base::net::client_key(s.parse().unwrap());
        let (first, second) = (key("::ffff:192.0.2.1"), key("::ffff:192.0.2.2"));
        let held: Vec<_> = (0..PENDING_PER_ADDRESS)
            .map(|_| gate.enter(&first))
            .collect();
        assert!(held.iter().all(Option::is_some));
        assert!(gate.enter(&first).is_none());
        assert!(gate.enter(&second).is_some());
    }
}
