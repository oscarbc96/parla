//! The event socket (protocol section 10).
//!
//! One task per `events()` stream. It connects with the bearer token, `after`
//! and `epoch`, maps durable events to [`ProviderEvent`]s and reconnects with
//! jittered exponential backoff. The resume cursor is the last `seq` the
//! consumer actually took off the stream: the stamp travels with each queued
//! event and is applied when the stream is polled, so events still buffered
//! when a stream is dropped are replayed to the next one. No polling and no
//! idle timers: the only timer on an open socket is the keepalive deadline.

use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use domain::ProviderEvent;
use futures::StreamExt;
use futures::stream::BoxStream;
use protocol as p;
use tokio::sync::mpsc;
use web_time::Instant;

use crate::map;
use crate::runtime::{SocketError, SocketMessage, SocketStream, Transport};

/// Where the event log resumes from (`epoch` names the log, section 10.2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub epoch: Option<String>,
    pub seq: Option<u64>,
}

impl Cursor {
    /// A bootstrap snapshot reflects every event up to `seq`. In the same log
    /// the cursor never moves back; a new log replaces it.
    pub fn adopt_snapshot(&mut self, epoch: &str, seq: u64) {
        if self.epoch.as_deref() == Some(epoch) {
            self.seq = Some(self.seq.map_or(seq, |s| s.max(seq)));
        } else {
            self.epoch = Some(epoch.to_owned());
            self.seq = Some(seq);
        }
    }

    /// The consumer took an event of log `epoch`; ignored when the log changed.
    pub fn applied(&mut self, epoch: &str, seq: u64) {
        if self.epoch.as_deref() == Some(epoch) {
            self.seq = Some(self.seq.map_or(seq, |s| s.max(seq)));
        }
    }
}

pub type SharedCursor = Arc<Mutex<Cursor>>;

/// The people whose presence the user watches (§10.4). Kept so a reconnect
/// subscribes again; at most [`MAX_WATCHED`] ids.
#[derive(Default)]
pub struct Watch {
    users: Mutex<Vec<String>>,
    changed: tokio::sync::Notify,
}

/// Most ids kept in a watch list.
pub const MAX_WATCHED: usize = 1000;

impl Watch {
    /// Replaces the list and wakes the open socket, if any.
    pub fn set(&self, users: Vec<String>) {
        if let Ok(mut u) = self.users.lock() {
            *u = users.into_iter().take(MAX_WATCHED).collect();
        }
        self.changed.notify_one();
    }

    fn frame(&self) -> Option<String> {
        let users = self.users.lock().ok()?.clone();
        serde_json::to_string(&p::ClientFrame::PresenceSubscribe { users }).ok()
    }
}

/// Most often the server takes an `active` frame (section 10.4): one write per
/// 30 seconds per device, the rest are ignored.
pub const ACTIVE_EVERY: Duration = Duration::from_secs(30);

/// The "person is using the app" signal. [`Activity::touch`] is called on input
/// and costs one lock and a comparison; at most one frame per
/// [`ACTIVE_EVERY`] wakes the socket. No timer: nothing runs until input does.
#[derive(Default)]
pub struct Activity {
    last: Mutex<Option<Instant>>,
    wake: tokio::sync::Notify,
}

impl Activity {
    /// Whether a frame is due at `now` (and, if so, records it).
    fn due(&self, now: Instant) -> bool {
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        match *last {
            Some(t) if now.duration_since(t) < ACTIVE_EVERY => false,
            _ => {
                *last = Some(now);
                true
            }
        }
    }

    /// Input happened: wakes the open socket when a frame is due.
    pub fn touch(&self) {
        if self.due(Instant::now()) {
            self.wake.notify_one();
        }
    }
}

/// Re-reads discovery for the socket address (`4010`, or a long outage): an
/// operator may have moved the server.
#[derive(Clone)]
pub struct Rediscover {
    pub http: crate::http::Client,
    pub address: String,
    /// The `host:port` the first discovery named for the socket: a later answer
    /// may name it too, besides the server address's own host and port.
    pub known_host: Option<String>,
}

impl Rediscover {
    /// The socket base now, when discovery answers and still speaks this
    /// protocol.
    async fn events_base(&self) -> Option<String> {
        let d = crate::api::discover(&self.http, &self.address).await.ok()?;
        match crate::api::checked_events_base(
            &d.events_url,
            &self.address,
            self.known_host.as_deref(),
        ) {
            Ok(b) => Some(b),
            Err(e) => {
                log::warn!("native events: rediscovery refused: {e}");
                None
            }
        }
    }
}

#[derive(Clone)]
pub struct Cfg {
    /// People to watch.
    pub watch: Arc<Watch>,
    /// User activity, sent as `active` frames.
    pub activity: Arc<Activity>,
    /// `ws://` or `wss://` base from discovery.
    pub events_base: String,
    pub rediscover: Rediscover,
    pub workspace: String,
    pub creds: Arc<crate::auth::Credentials>,
    /// `limits.keepalive_s`.
    pub keepalive: Duration,
    pub cursor: SharedCursor,
    /// Remembers message uuids for permalinks.
    pub permalinks: Arc<crate::permalink::Permalinks>,
    /// Key frames and rosters for encrypted calls.
    pub keys: Arc<crate::e2ee::KeyRouter>,
    /// The runtime and the socket library the stream runs on.
    pub transport: Transport,
}

struct Item {
    stamp: Option<(String, u64)>,
    event: ProviderEvent,
}

pub fn stream(cfg: Cfg) -> BoxStream<'static, ProviderEvent> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Item>();
    let cursor = cfg.cursor.clone();
    let rt = cfg.transport.rt.clone();
    rt.spawn(Box::pin(crate::send::sendable(run(cfg, tx))));
    futures::stream::poll_fn(move |cx| match rx.poll_recv(cx) {
        Poll::Ready(Some(item)) => {
            if let Some((epoch, seq)) = item.stamp
                && let Ok(mut c) = cursor.lock()
            {
                c.applied(&epoch, seq);
            }
            Poll::Ready(Some(item.event))
        }
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Pending => Poll::Pending,
    })
    .boxed()
}

// ---- pure helpers

/// Backoff before reconnect `attempt` (0 is the first): 1 s doubling to 60 s,
/// with `jitter` in `[0, 1)` taking up to half of it off.
pub fn backoff(attempt: u32, jitter: f64) -> Duration {
    let base = Duration::from_secs(1u64 << attempt.min(6)).min(Duration::from_secs(60));
    base.mul_f64(1.0 - 0.5 * jitter.clamp(0.0, 1.0))
}

pub(crate) fn jitter_sample(attempt: u32) -> f64 {
    let nanos = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    f64::from(nanos.wrapping_mul(2_654_435_761).wrapping_add(attempt) % 1000) / 1000.0
}

/// What a close code asks of the client (section 10.5).
#[derive(Debug, PartialEq, Eq)]
pub enum OnClose {
    /// `4003`: the device, the user or the membership was revoked (also when
    /// the organisation began to require a second factor): stop.
    SessionOver,
    /// `4001`: the access token ran out. Renew it and reconnect; when there
    /// is nothing to renew with, the session is over.
    Renew,
    /// `4010`: the server is going away. Read discovery again, then reconnect.
    GoingAway,
    /// `4008` (slow consumer, or a catch-up over the cap), a dropped
    /// connection, anything else: reconnect with `after`, which loses nothing.
    Reconnect,
}

pub fn on_close(code: u16) -> OnClose {
    match code {
        p::CLOSE_TOKEN_REVOKED => OnClose::SessionOver,
        p::CLOSE_TOKEN_EXPIRED => OnClose::Renew,
        p::CLOSE_GOING_AWAY => OnClose::GoingAway,
        _ => OnClose::Reconnect,
    }
}

/// Consecutive failed connections after which discovery is read again.
const REDISCOVER_AFTER: u32 = 3;

pub fn socket_url(base: &str, workspace: &str, epoch: Option<&str>, seq: Option<u64>) -> String {
    let path = match (epoch, seq) {
        (Some(e), Some(s)) => p::paths::events(workspace, s, e),
        _ => format!("{}/events", p::paths::workspace(workspace)),
    };
    format!("{base}{path}")
}

// ---- the task

enum Outcome {
    ConsumerGone,
    SessionOver,
    /// The token was turned down as expired (`4001`, or `401` on connect).
    Expired {
        announced: bool,
    },
    /// `4010`.
    GoingAway {
        announced: bool,
    },
    /// `announced`: a `hello` was seen on this connection.
    Retry {
        announced: bool,
    },
}

fn put(
    tx: &mpsc::UnboundedSender<Item>,
    stamp: Option<(String, u64)>,
    event: ProviderEvent,
) -> bool {
    tx.send(Item { stamp, event }).is_ok()
}

async fn run(cfg: Cfg, tx: mpsc::UnboundedSender<Item>) {
    let (mut epoch, mut seq) = {
        let c = cfg.cursor.lock().map(|c| c.clone()).unwrap_or_default();
        (c.epoch, c.seq)
    };
    let mut base = cfg.events_base.clone();
    let mut attempt = 0u32;
    let mut was_connected = false;
    // A renewal is allowed once per stretch without a `hello`: a token that
    // is turned down again right after a renewal ends the session instead of
    // looping.
    let mut renewed = false;
    loop {
        if tx.is_closed() {
            return;
        }
        let url = socket_url(&base, &cfg.workspace, epoch.as_deref(), seq);
        let used = cfg.creds.access();
        let connected = tokio::select! {
            r = cfg.transport.socket.connect(&url, &used) => r,
            () = tx.closed() => return,
        };
        let outcome = match connected {
            Ok(mut sock) => {
                let o = session(
                    &cfg,
                    &mut *sock,
                    &tx,
                    &mut epoch,
                    &mut seq,
                    &mut was_connected,
                )
                .await;
                if matches!(
                    o,
                    Outcome::Retry { announced: true }
                        | Outcome::Expired { announced: true }
                        | Outcome::GoingAway { announced: true }
                ) {
                    renewed = false; // the socket worked: the token was good
                }
                o
            }
            Err(SocketError::Unauthorized) => Outcome::Expired { announced: false },
            Err(e) => {
                log::debug!("native events: connect failed: {e}");
                Outcome::Retry { announced: false }
            }
        };
        let announced = match outcome {
            Outcome::ConsumerGone => return,
            Outcome::SessionOver => {
                let _ = put(&tx, None, ProviderEvent::SessionExpired);
                return;
            }
            Outcome::Expired { announced } => {
                if renewed {
                    let _ = put(&tx, None, ProviderEvent::SessionExpired);
                    return;
                }
                renewed = true;
                match cfg.creds.renew(&used).await {
                    Ok(true) => {
                        if announced && !put(&tx, None, ProviderEvent::Disconnected) {
                            return;
                        }
                        continue; // reconnect at once with the new token
                    }
                    Ok(false) | Err(domain::ProviderError::SessionExpired) => {
                        let _ = put(&tx, None, ProviderEvent::SessionExpired);
                        return;
                    }
                    Err(e) => {
                        // The token endpoint could not be reached: try again
                        // after the backoff, with the renewal still to do.
                        log::debug!("native events: renewal failed: {e}");
                        renewed = false;
                        announced
                    }
                }
            }
            Outcome::GoingAway { announced } => {
                if let Some(b) = cfg.rediscover.events_base().await {
                    base = b;
                }
                announced
            }
            Outcome::Retry { announced } => announced,
        };
        if announced {
            attempt = 0;
            if !put(&tx, None, ProviderEvent::Disconnected) {
                return;
            }
        } else if attempt + 1 == REDISCOVER_AFTER
            && let Some(b) = cfg.rediscover.events_base().await
        {
            base = b;
        }
        let wait = backoff(attempt, jitter_sample(attempt));
        attempt = attempt.saturating_add(1);
        tokio::select! {
            () = cfg.transport.rt.sleep(wait) => {}
            () = tx.closed() => return,
        }
    }
}

async fn session(
    cfg: &Cfg,
    sock: &mut dyn SocketStream,
    tx: &mpsc::UnboundedSender<Item>,
    epoch: &mut Option<String>,
    seq: &mut Option<u64>,
    was_connected: &mut bool,
) -> Outcome {
    let mut hello: Option<(String, u64)> = None;
    let ping_after = cfg.keepalive;
    let dead_after = cfg.keepalive.mul_f64(2.5);
    let mut last = Instant::now();
    let mut pinged = false;
    loop {
        let deadline = last + if pinged { dead_after } else { ping_after };
        let msg = tokio::select! {
            m = sock.next() => m,
            () = tx.closed() => return Outcome::ConsumerGone,
            () = cfg.watch.changed.notified() => {
                if hello.is_some()
                    && let Some(f) = cfg.watch.frame()
                    && sock.send_text(f).await.is_err()
                {
                    return Outcome::Retry { announced: true };
                }
                continue;
            }
            () = cfg.activity.wake.notified() => {
                if hello.is_some()
                    && let Ok(f) = serde_json::to_string(&p::ClientFrame::Active {})
                    && sock.send_text(f).await.is_err()
                {
                    return Outcome::Retry { announced: true };
                }
                continue;
            }
            () = cfg.transport.rt.sleep(deadline.saturating_duration_since(Instant::now())) => {
                if pinged {
                    return Outcome::Retry { announced: hello.is_some() };
                }
                if sock.send_ping().await.is_err() {
                    return Outcome::Retry { announced: hello.is_some() };
                }
                pinged = true;
                continue;
            }
        };
        last = Instant::now();
        pinged = false;
        let text = match msg {
            Some(Ok(SocketMessage::Text(t))) => t,
            Some(Ok(SocketMessage::Close(code))) => {
                let code = code.unwrap_or(1005);
                let announced = hello.is_some();
                return match on_close(code) {
                    OnClose::SessionOver => Outcome::SessionOver,
                    OnClose::Renew => Outcome::Expired { announced },
                    OnClose::GoingAway => Outcome::GoingAway { announced },
                    OnClose::Reconnect => Outcome::Retry { announced },
                };
            }
            Some(Ok(_)) => continue,
            Some(Err(_)) | None => {
                return Outcome::Retry {
                    announced: hello.is_some(),
                };
            }
        };
        let Ok(frame) = serde_json::from_str::<p::ServerFrame>(&text) else {
            log::warn!("native events: unreadable frame");
            continue;
        };
        match frame {
            p::ServerFrame::Hello {
                seq: head,
                epoch: e,
            } => {
                if epoch.is_none() {
                    *epoch = Some(e.clone());
                    seq.get_or_insert(head);
                    if let Ok(mut c) = cfg.cursor.lock()
                        && c.epoch.is_none()
                    {
                        c.epoch = Some(e.clone());
                        c.seq.get_or_insert(head);
                    }
                }
                hello = Some((e, head));
                if !put(
                    tx,
                    None,
                    ProviderEvent::Connected {
                        reconnect: *was_connected,
                    },
                ) {
                    return Outcome::ConsumerGone;
                }
                if *was_connected {
                    cfg.keys.resync();
                }
                *was_connected = true;
                if let Some(f) = cfg.watch.frame()
                    && cfg.watch.users.lock().is_ok_and(|u| !u.is_empty())
                    && sock.send_text(f).await.is_err()
                {
                    return Outcome::Retry { announced: true };
                }
            }
            p::ServerFrame::Reset { reason } => {
                // The log cannot resume. The trait has no resync signal, so
                // report a reconnect: the shell then catches up from counts
                // and history. Continue from the head the server announced.
                log::info!("native events: reset ({reason})");
                if let Some((e, head)) = hello.clone() {
                    *epoch = Some(e.clone());
                    *seq = Some(head);
                    if let Ok(mut c) = cfg.cursor.lock() {
                        c.epoch = Some(e);
                        c.seq = Some(head);
                    }
                }
                cfg.keys.resync();
                if !put(tx, None, ProviderEvent::Connected { reconnect: true }) {
                    return Outcome::ConsumerGone;
                }
            }
            p::ServerFrame::Pong => {}
            p::ServerFrame::Event(p::DurableEvent { seq: s, event }) => {
                if seq.is_some_and(|cur| s <= cur) {
                    continue; // at-least-once delivery: already queued
                }
                *seq = Some(s);
                if let p::Event::MessagePosted { message } | p::Event::MessageUpdated { message } =
                    &event
                {
                    cfg.permalinks.note(message);
                }
                let is_call = matches!(
                    &event,
                    p::Event::CallStarted { .. } | p::Event::CallUpdated { .. }
                );
                if let p::Event::CallStarted { call } | p::Event::CallUpdated { call } = &event {
                    cfg.keys.call(call);
                }
                if let Some(ev) = map::prefs_visibility(&event)
                    && !put(tx, None, ev)
                {
                    return Outcome::ConsumerGone;
                }
                if let Some(mut ev) = map::event(event) {
                    // Whether the call is a webinar is in the JSON only.
                    if is_call && let ProviderEvent::LiveCallUpdated(h) = &mut ev {
                        h.webinar = crate::webinar::live_call_webinar(
                            &crate::webinar::frame_call_kind(text.as_str()),
                        );
                    }
                    let stamp = epoch.clone().map(|e| (e, s));
                    if !put(tx, stamp, ev) {
                        return Outcome::ConsumerGone;
                    }
                }
            }
            p::ServerFrame::Ephemeral(e) => {
                cfg.keys.ephemeral(&e, text.as_str());
                if let Some(ev) = map::ephemeral(e)
                    && !put(tx, None, ev)
                {
                    return Outcome::ConsumerGone;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_from_one_to_sixty_seconds() {
        let secs = |a| backoff(a, 0.0).as_secs();
        assert_eq!(
            [
                secs(0),
                secs(1),
                secs(2),
                secs(5),
                secs(6),
                secs(7),
                secs(40)
            ],
            [1, 2, 4, 32, 60, 60, 60]
        );
    }

    #[test]
    fn jitter_takes_up_to_half() {
        assert_eq!(backoff(3, 0.0), Duration::from_secs(8));
        assert_eq!(backoff(3, 0.999999).as_millis(), 4000);
        assert!(backoff(0, 0.5) >= Duration::from_millis(750));
        for a in 0..10 {
            let d = backoff(a, jitter_sample(a));
            assert!(d <= Duration::from_secs(60) && d >= Duration::from_millis(500));
        }
    }

    #[test]
    fn active_frames_are_at_most_one_per_thirty_seconds() {
        let a = Activity::default();
        let t0 = Instant::now();
        assert!(a.due(t0), "the first input is sent");
        assert!(!a.due(t0 + Duration::from_secs(1)));
        assert!(!a.due(t0 + Duration::from_secs(29)));
        assert!(a.due(t0 + Duration::from_secs(30)));
        assert!(!a.due(t0 + Duration::from_secs(31)));
    }

    #[test]
    fn input_wakes_the_socket_once_per_window() {
        use futures::FutureExt as _;
        let a = Activity::default();
        a.touch();
        assert!(a.wake.notified().now_or_never().is_some(), "woken");
        a.touch(); // inside the 30 seconds: no new wake
        assert!(a.wake.notified().now_or_never().is_none());
    }

    #[test]
    fn the_active_frame_is_the_bare_wire_frame() {
        assert_eq!(
            serde_json::to_string(&p::ClientFrame::Active {}).unwrap(),
            r#"{"type":"active"}"#
        );
    }

    #[test]
    fn close_codes() {
        assert_eq!(on_close(4001), OnClose::Renew);
        assert_eq!(on_close(4003), OnClose::SessionOver);
        assert_eq!(on_close(4008), OnClose::Reconnect);
        assert_eq!(on_close(4010), OnClose::GoingAway);
        assert_eq!(on_close(1006), OnClose::Reconnect);
        // Over the frame limit is not a slow consumer, and resumes the same.
        assert_eq!(on_close(1008), OnClose::Reconnect);
    }

    #[test]
    fn cursor_never_moves_back_within_a_log() {
        let mut c = Cursor::default();
        c.adopt_snapshot("e1", 10);
        c.applied("e1", 12);
        c.adopt_snapshot("e1", 11);
        assert_eq!(c.seq, Some(12));
        c.applied("e0", 99); // stale log: ignored
        assert_eq!(c.seq, Some(12));
        c.adopt_snapshot("e2", 3); // new log replaces
        assert_eq!((c.epoch.as_deref(), c.seq), (Some("e2"), Some(3)));
    }

    #[test]
    fn socket_urls() {
        assert_eq!(
            socket_url("ws://h/api", "w_1", None, None),
            "ws://h/api/v1/workspaces/w_1/events"
        );
        assert_eq!(
            socket_url("ws://h/api", "w_1", Some("e_1"), Some(7)),
            "ws://h/api/v1/workspaces/w_1/events?after=7&epoch=e_1"
        );
    }

    // ---- the seams: a scripted runtime and socket stand in for tokio and the
    // WebSocket, as the browser build does.

    use crate::runtime::{EventSocket, Runtime, SocketError, SocketMessage, SocketStream};
    use futures::future::BoxFuture;

    /// Records every sleep. A backoff wait passes at once; a keepalive
    /// deadline passes when the test calls `fire.notify_one()`.
    #[derive(Default)]
    struct FakeRuntime {
        slept: Mutex<Vec<Duration>>,
        spawned: Mutex<usize>,
        fire: Arc<tokio::sync::Notify>,
    }

    impl Runtime for FakeRuntime {
        fn spawn(&self, fut: BoxFuture<'static, ()>) {
            *self.spawned.lock().unwrap() += 1;
            drop(tokio::spawn(fut));
        }
        fn sleep(&self, after: Duration) -> BoxFuture<'static, ()> {
            self.slept.lock().unwrap().push(after);
            // The keepalive deadline must not win every race against a frame.
            if after < Duration::from_secs(5) {
                Box::pin(async {})
            } else {
                let fire = self.fire.clone();
                Box::pin(async move { fire.notified().await })
            }
        }
    }

    /// One connection attempt: it fails, the server refuses the token, or a
    /// socket opens that delivers `frames` and then stays silent (but answers
    /// each keepalive ping with a `pong`, counted in `pings`).
    enum Attempt {
        Fail,
        Refuse,
        Open(Vec<SocketMessage>, Arc<Mutex<usize>>),
    }

    struct ScriptedSocket {
        attempts: Mutex<std::collections::VecDeque<Attempt>>,
        tokens: Mutex<Vec<String>>,
        urls: Mutex<Vec<String>>,
    }

    struct Open {
        frames: std::collections::VecDeque<SocketMessage>,
        pings: Arc<Mutex<usize>>,
        pong_due: bool,
    }

    impl SocketStream for Open {
        fn next(&mut self) -> BoxFuture<'_, Option<Result<SocketMessage, SocketError>>> {
            Box::pin(async move {
                if let Some(m) = self.frames.pop_front() {
                    return Some(Ok(m));
                }
                if std::mem::take(&mut self.pong_due) {
                    return Some(Ok(SocketMessage::Text(r#"{"type":"pong"}"#.into())));
                }
                futures::future::pending().await
            })
        }
        fn send_text(&mut self, _: String) -> BoxFuture<'_, Result<(), SocketError>> {
            Box::pin(async { Ok(()) })
        }
        fn send_ping(&mut self) -> BoxFuture<'_, Result<(), SocketError>> {
            *self.pings.lock().unwrap() += 1;
            self.pong_due = true;
            Box::pin(async { Ok(()) })
        }
    }

    impl EventSocket for ScriptedSocket {
        fn connect(
            &self,
            url: &str,
            token: &str,
        ) -> BoxFuture<'static, Result<Box<dyn SocketStream>, SocketError>> {
            self.urls.lock().unwrap().push(url.to_owned());
            self.tokens.lock().unwrap().push(token.to_owned());
            let next = self.attempts.lock().unwrap().pop_front();
            Box::pin(async move {
                match next {
                    Some(Attempt::Open(frames, pings)) => Ok(Box::new(Open {
                        frames: frames.into(),
                        pings,
                        pong_due: false,
                    })
                        as Box<dyn SocketStream>),
                    Some(Attempt::Refuse) => Err(SocketError::Unauthorized),
                    Some(Attempt::Fail) | None => Err(SocketError::Other("refused".into())),
                }
            })
        }
    }

    fn cfg(transport: Transport) -> Cfg {
        cfg_with(transport, None)
    }

    fn cfg_with(transport: Transport, refresher: Option<crate::auth::Refresher>) -> Cfg {
        Cfg {
            watch: Arc::default(),
            activity: Arc::default(),
            events_base: "ws://127.0.0.1:9".into(),
            rediscover: Rediscover {
                http: crate::http::Client::new(),
                address: "127.0.0.1:9".into(),
                known_host: None,
            },
            workspace: "w1".into(),
            creds: Arc::new(crate::auth::Credentials::new(
                crate::auth::Tokens {
                    access: "access-token-1".into(),
                    refresh: refresher.as_ref().map(|_| "refresh-1".to_owned()),
                    expires_in: None,
                    device_id: None,
                    user_id: None,
                },
                refresher,
                None,
            )),
            keepalive: Duration::from_secs(30),
            cursor: Arc::default(),
            permalinks: Arc::new(crate::permalink::Permalinks::new(None)),
            keys: Arc::default(),
            transport,
        }
    }

    fn hello() -> SocketMessage {
        SocketMessage::Text(r#"{"type":"hello","seq":5,"epoch":"e1"}"#.into())
    }

    #[tokio::test]
    async fn the_stream_runs_on_the_given_runtime_and_socket() {
        let rt = Arc::new(FakeRuntime::default());
        let socket = Arc::new(ScriptedSocket {
            // The first attempt is refused, the second one opens: one backoff
            // wait in between, taken from the runtime's timer.
            attempts: Mutex::new(
                vec![Attempt::Fail, Attempt::Open(vec![hello()], Arc::default())].into(),
            ),
            tokens: Mutex::default(),
            urls: Mutex::default(),
        });
        let mut events = stream(cfg(Transport::new(rt.clone(), socket.clone())));
        let first = events.next().await;
        assert!(
            matches!(first, Some(ProviderEvent::Connected { reconnect: false })),
            "{first:?}"
        );
        assert_eq!(*rt.spawned.lock().unwrap(), 1, "the task is the runtime's");
        let slept: Vec<_> = rt
            .slept
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|d| *d < Duration::from_secs(5))
            .collect();
        assert_eq!(slept.len(), 1, "one backoff wait: {slept:?}");
        assert!(slept[0] >= Duration::from_millis(500) && slept[0] <= Duration::from_secs(1));
        assert_eq!(
            *socket.tokens.lock().unwrap(),
            ["access-token-1", "access-token-1"],
            "the token goes to the socket seam"
        );
        assert!(
            socket
                .urls
                .lock()
                .unwrap()
                .iter()
                .all(|u| !u.contains("access-token-1")),
            "never in the URL"
        );
    }

    fn scripted(attempts: Vec<Attempt>) -> Arc<ScriptedSocket> {
        Arc::new(ScriptedSocket {
            attempts: Mutex::new(attempts.into()),
            tokens: Mutex::default(),
            urls: Mutex::default(),
        })
    }

    async fn token_server(hits: u64) -> wiremock::MockServer {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-token-2", "refresh_token": "refresh-2"
            })))
            .expect(hits)
            .mount(&s)
            .await;
        s
    }

    fn refresher(s: &wiremock::MockServer) -> crate::auth::Refresher {
        crate::auth::Refresher {
            http: crate::http::Client::new(),
            token_endpoint: format!("{}/token", s.uri()),
            client_id: "parla-web".into(),
        }
    }

    #[tokio::test]
    async fn a_refused_token_is_renewed_once_and_the_session_goes_on() {
        let server = token_server(1).await;
        let rt = Arc::new(FakeRuntime::default());
        let socket = scripted(vec![
            Attempt::Refuse,
            Attempt::Open(vec![hello()], Arc::default()),
        ]);
        let mut events = stream(cfg_with(
            Transport::new(rt, socket.clone()),
            Some(refresher(&server)),
        ));
        let first = events.next().await;
        assert!(
            matches!(first, Some(ProviderEvent::Connected { reconnect: false })),
            "{first:?}"
        );
        assert_eq!(
            *socket.tokens.lock().unwrap(),
            ["access-token-1", "access-token-2"],
            "the second attempt carries the renewed token"
        );
    }

    #[tokio::test]
    async fn a_token_refused_again_after_its_renewal_ends_the_session() {
        let server = token_server(1).await;
        let rt = Arc::new(FakeRuntime::default());
        let socket = scripted(vec![Attempt::Refuse, Attempt::Refuse]);
        let mut events = stream(cfg_with(
            Transport::new(rt, socket.clone()),
            Some(refresher(&server)),
        ));
        assert!(matches!(
            events.next().await,
            Some(ProviderEvent::SessionExpired)
        ));
        assert_eq!(socket.tokens.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_refused_token_with_no_refresh_token_ends_the_session() {
        let rt = Arc::new(FakeRuntime::default());
        let mut events = stream(cfg(Transport::new(rt, scripted(vec![Attempt::Refuse]))));
        assert!(matches!(
            events.next().await,
            Some(ProviderEvent::SessionExpired)
        ));
    }

    async fn until(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..200 {
            if ok() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("never happened: {what}");
    }

    #[test]
    fn a_server_error_close_is_a_retry_not_a_sign_out() {
        // 1013 (try again later): the server failed, the token is fine.
        assert!(matches!(on_close(1013), OnClose::Reconnect));
        assert!(matches!(on_close(1011), OnClose::Reconnect));
    }

    #[tokio::test]
    async fn a_quiet_socket_is_pinged_and_the_session_survives_the_pongs() {
        let rt = Arc::new(FakeRuntime::default());
        let pings = Arc::new(Mutex::new(0usize));
        let socket = scripted(vec![Attempt::Open(vec![hello()], pings.clone())]);
        let mut events = stream(cfg(Transport::new(rt.clone(), socket.clone())));
        assert!(matches!(
            events.next().await,
            Some(ProviderEvent::Connected { .. })
        ));
        for n in 1..=2 {
            // The keepalive deadline passes: the session pings, the server's
            // pong comes back and the same connection carries on.
            rt.fire.notify_one();
            until("a ping", || *pings.lock().unwrap() == n).await;
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
        }
        assert_eq!(socket.tokens.lock().unwrap().len(), 1, "no reconnect");
        let next = tokio::time::timeout(Duration::from_millis(50), events.next()).await;
        assert!(next.is_err(), "no event, nothing dropped: {next:?}");
    }

    /// `u3` follows the webinar `k1` over a socket that drops and comes back;
    /// meanwhile the server's stage list became `stage`.
    async fn role_after_a_drop(stage: serde_json::Value) -> domain::CallSignal {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/workspaces/w1/calls/k1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "k1", "kind": "webinar", "webinar": { "roles": stage }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let socket = scripted(vec![
            Attempt::Open(
                vec![hello(), SocketMessage::Close(Some(1006))],
                Arc::default(),
            ),
            Attempt::Open(vec![hello()], Arc::default()),
        ]);
        let cfg = cfg(Transport::new(Arc::new(FakeRuntime::default()), socket));
        let rt: Arc<dyn Runtime> = Arc::new(tokio::runtime::Handle::current());
        let api = crate::api::Api::with_runtime(
            crate::http::Client::new(),
            &server.uri(),
            cfg.creds.clone(),
            "w1".into(),
            rt.clone(),
        );
        let who = crate::signals::Follower {
            call: "k1".into(),
            me: "u3".into(),
            read: crate::webinar::read_role(&api, &rt, "k1", "u3"),
            rt,
        };
        let mut signals = crate::signals::signals_of(who, cfg.keys.subscribe_signals());
        let mut events = stream(cfg);
        loop {
            match events.next().await {
                Some(ProviderEvent::Connected { reconnect: true }) => break,
                Some(_) => {}
                None => panic!("the events ended"),
            }
        }
        tokio::time::timeout(Duration::from_secs(5), signals.next())
            .await
            .expect("the role is read again")
            .expect("the call goes on")
    }

    #[tokio::test]
    async fn a_role_change_missed_while_the_socket_was_down_is_learnt_when_it_returns() {
        for (stage, role) in [
            (
                serde_json::json!({"u1": "host"}),
                domain::CallRole::Attendee,
            ),
            (
                serde_json::json!({"u1": "host", "u3": "panelist"}),
                domain::CallRole::Panelist,
            ),
        ] {
            assert_eq!(
                role_after_a_drop(stage).await,
                domain::CallSignal::Role {
                    user: "u3".into(),
                    role,
                    by: None
                }
            );
        }
    }
}
