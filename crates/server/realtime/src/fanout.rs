//! Socket registry and fan-out. Per workspace a hub holds the connected
//! sockets: user, bounded outbound queue, close signal. A committed event is
//! filtered per socket, turned into a frame once (shared, not copied) and
//! queued with `try_send`; a full queue closes that socket with `4008`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::Utf8Bytes;
use protocol::{CLOSE_GOING_AWAY, CLOSE_SLOW_CONSUMER, DurableEvent, Event, Id, ServerFrame};
use tokio::sync::{mpsc, watch};

use crate::CallRosters;
use crate::bus::{BusMessage, WsKey};
use server_store::{Audience, EventRow, LiveUsers, Storage};

/// One queued frame. `seq` is set for durable events (the socket skips what it
/// already sent).
#[derive(Clone, Debug)]
pub struct Outbound {
    pub seq: Option<u64>,
    pub frame: Utf8Bytes,
}

/// Told when a user's first socket opens and their last one closes (presence).
pub trait SocketObserver: Send + Sync + 'static {
    /// A socket of `user` was registered; `storage` is the workspace's.
    fn connected(&self, key: &WsKey, user: &str, storage: &dyn Storage);
    /// A socket of `user` went away.
    fn disconnected(&self, key: &WsKey, user: &str);
}

struct Socket {
    id: u64,
    user: Id,
    /// The device whose token opened the socket (empty when unknown).
    device: Id,
    /// The scopes of a personal or bot token: the durable events it hears are
    /// the ones those scopes cover. `None` for every other credential.
    scope: Option<Arc<str>>,
    /// The session or token holds the `admin` scope: `policies_changed` tells
    /// an administrator without it a member's right to administer.
    admin: bool,
    /// Users whose presence this socket receives (`presence_subscribe`).
    subs: Mutex<HashSet<Id>>,
    tx: mpsc::Sender<Outbound>,
    close: watch::Sender<Option<u16>>,
    /// The user's membership has an end date (a guest): the audience checks
    /// it on every delivery.
    expiring: AtomicBool,
    /// A close was requested through the hub: nothing more is queued for
    /// this socket (what was queued before is still flushed).
    closing: AtomicBool,
    /// The connection id the client gave (`connection` query parameter):
    /// requests that carry it as `X-Parla-Connection` are not echoed to it.
    conn: Mutex<Option<String>>,
}

impl Socket {
    /// Queues a frame unless a close was requested: a socket being cut takes
    /// nothing new, even while its task is still writing (no cut, no metric).
    fn offer(&self, o: Outbound) -> Result<(), mpsc::error::TrySendError<Outbound>> {
        if self.closing.load(Ordering::Acquire) {
            return Ok(());
        }
        self.tx.try_send(o)
    }

    /// Asks the socket task to close with `code` and stops intake at once.
    fn request_close(&self, code: u16) {
        self.closing.store(true, Ordering::Release);
        let _ = self.close.send(Some(code));
    }
}

struct HubInner {
    sockets: Vec<Arc<Socket>>,
    /// Highest `seq` handed to the sockets of this hub.
    delivered: u64,
}

struct Hub {
    org: Id,
    ws: Id,
    storage: Arc<dyn Storage>,
    /// The call groups, for a `call_started` or `call_updated` frame's
    /// roster (design D 6.2).
    rosters: Arc<std::sync::OnceLock<Arc<dyn CallRosters>>>,
    inner: Mutex<HubInner>,
    /// Rows read from the log per page when catching up, and the most one
    /// catch-up reads before the sockets are told to resume themselves.
    gap_page: usize,
    gap_max: usize,
}

/// Rows per page of a catch-up read, and the most one catch-up delivers.
/// Past the cap the affected sockets are closed with `4008` and resume from
/// the log on their own, so a long gap never sits in memory.
const GAP_PAGE: usize = 500;
const GAP_MAX_ROWS: usize = 10_000;

/// Told when access ends, so the media sessions of the same people end with
/// their event sockets (spec 8.6.5).
pub trait AccessCut: Send + Sync + 'static {
    fn user(&self, org: &str, user: &str);
    fn device(&self, org: &str, device: &str);
    fn all(&self);
}

pub struct Fanout {
    cut: std::sync::OnceLock<Arc<dyn AccessCut>>,
    observer: std::sync::OnceLock<Arc<dyn SocketObserver>>,
    hubs: Mutex<HashMap<WsKey, Arc<Hub>>>,
    closing: AtomicBool,
    next_id: AtomicU64,
    queue_cap: usize,
    /// `(page, cap)` for hubs created from now on.
    gap: Mutex<(usize, usize)>,
    /// Where a call's roster comes from, once the server wired it in.
    rosters: Arc<std::sync::OnceLock<Arc<dyn CallRosters>>>,
}

/// A registered socket's receiving side. Dropping it unregisters the socket.
pub struct Registration {
    pub rx: mpsc::Receiver<Outbound>,
    pub close: watch::Receiver<Option<u16>>,
    fanout: Arc<Fanout>,
    key: WsKey,
    id: u64,
}

impl Registration {
    /// This socket's id within the fan-out.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Stops the queue taking frames: what is queued stays readable, a later
    /// delivery finds the channel closed and the hub prunes the socket (a
    /// closed queue is a gone socket, not a slow one: no cut, no metric).
    pub fn stop_intake(&mut self) {
        self.rx.close();
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.fanout.unregister(&self.key, self.id);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Fanout {
    pub fn new(queue_cap: usize) -> Arc<Self> {
        Arc::new(Self {
            cut: std::sync::OnceLock::new(),
            observer: std::sync::OnceLock::new(),
            hubs: Mutex::new(HashMap::new()),
            closing: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            queue_cap: queue_cap.max(1),
            gap: Mutex::new((GAP_PAGE, GAP_MAX_ROWS)),
            rosters: Arc::new(std::sync::OnceLock::new()),
        })
    }

    /// Wires in the call groups (once, at start).
    pub fn set_rosters(&self, rosters: Arc<dyn CallRosters>) {
        let _ = self.rosters.set(rosters);
    }

    /// Test hook: the page size and row cap of catch-up reads, for hubs
    /// created after this call.
    #[doc(hidden)]
    pub fn set_gap_limits(&self, page: usize, max_rows: usize) {
        *lock(&self.gap) = (page.max(1), max_rows.max(1));
    }

    /// Adds a socket. `head` is the workspace's log head, used only when the
    /// hub is created.
    pub fn register(
        self: &Arc<Self>,
        key: WsKey,
        storage: Arc<dyn Storage>,
        user: Id,
        head: u64,
    ) -> Registration {
        self.register_for(key, storage, user, String::new(), head)
    }

    /// [`register`](Self::register) for a socket opened by `device`, so that
    /// revoking the device closes it.
    pub fn register_for(
        self: &Arc<Self>,
        key: WsKey,
        storage: Arc<dyn Storage>,
        user: Id,
        device: Id,
        head: u64,
    ) -> Registration {
        self.register_scoped(key, storage, user, device, None, true, head)
    }

    /// [`register_for`](Self::register_for) for a token with named scopes: the
    /// socket hears only the durable events those scopes cover. `admin` says
    /// whether the session or token holds the `admin` scope.
    #[allow(clippy::too_many_arguments)]
    pub fn register_scoped(
        self: &Arc<Self>,
        key: WsKey,
        storage: Arc<dyn Storage>,
        user: Id,
        device: Id,
        scope: Option<String>,
        admin: bool,
        head: u64,
    ) -> Registration {
        let (tx, rx) = mpsc::channel(self.queue_cap);
        let (close_tx, close) = watch::channel(None);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if self.closing.load(Ordering::Acquire) {
            let _ = close_tx.send(Some(CLOSE_GOING_AWAY));
        }
        let user_for_observer = user.clone();
        let socket = Arc::new(Socket {
            id,
            user,
            device,
            scope: scope.map(Arc::from),
            admin,
            subs: Mutex::new(HashSet::new()),
            tx,
            close: close_tx,
            expiring: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            conn: Mutex::new(None),
        });
        let storage_for_observer = storage.clone();
        let mut hubs = lock(&self.hubs);
        let (gap_page, gap_max) = *lock(&self.gap);
        let hub = hubs.entry(key.clone()).or_insert_with(|| {
            Arc::new(Hub {
                gap_page,
                gap_max,
                org: key.org.clone(),
                ws: key.ws.clone(),
                storage,
                rosters: self.rosters.clone(),
                inner: Mutex::new(HubInner {
                    sockets: vec![],
                    delivered: head,
                }),
            })
        });
        lock(&hub.inner).sockets.push(socket);
        drop(hubs);
        if let Some(o) = self.observer.get() {
            o.connected(&key, &user_for_observer, &*storage_for_observer);
        }
        Registration {
            rx,
            close,
            fanout: self.clone(),
            key,
            id,
        }
    }

    fn unregister(&self, key: &WsKey, id: u64) {
        let mut gone: Option<Id> = None;
        {
            let mut hubs = lock(&self.hubs);
            if let Some(hub) = hubs.get(key) {
                let (empty, user) = {
                    let mut inner = lock(&hub.inner);
                    let user = inner
                        .sockets
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.user.clone());
                    inner.sockets.retain(|s| s.id != id);
                    (inner.sockets.is_empty(), user)
                };
                gone = user;
                if empty {
                    hubs.remove(key);
                }
            }
        }
        if let (Some(o), Some(user)) = (self.observer.get(), gone) {
            o.disconnected(key, &user);
        }
    }

    /// Installs the presence observer (once).
    pub fn set_observer(&self, observer: Arc<dyn SocketObserver>) {
        let _ = self.observer.set(observer);
    }

    /// Marks a socket whose membership ends on a date, so that deliveries
    /// skip it (and close it) once that date has passed.
    pub fn set_expiring(&self, key: &WsKey, socket: u64) {
        if let Some(hub) = self.hub(key) {
            for s in &lock(&hub.inner).sockets {
                if s.id == socket {
                    s.expiring.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// Records the client's connection id for echo suppression.
    pub fn set_connection(&self, key: &WsKey, socket: u64, conn: &str) {
        if let Some(hub) = self.hub(key) {
            for s in &lock(&hub.inner).sockets {
                if s.id == socket {
                    *lock(&s.conn) = Some(conn.to_owned());
                }
            }
        }
    }

    /// Replaces the presence subscriptions of one socket.
    pub fn set_subscriptions(&self, key: &WsKey, socket: u64, users: HashSet<Id>) {
        if let Some(hub) = self.hub(key) {
            for s in &lock(&hub.inner).sockets {
                if s.id == socket {
                    *lock(&s.subs) = users;
                    return;
                }
            }
        }
    }

    /// Sends an ephemeral event to one socket.
    pub fn send_to(&self, key: &WsKey, socket: u64, event: &protocol::Ephemeral) {
        let Some(frame) = to_frame(&ServerFrame::Ephemeral(event.clone())) else {
            return;
        };
        if let Some(hub) = self.hub(key) {
            let mut inner = lock(&hub.inner);
            let mut dead = None;
            if let Some(s) = inner.sockets.iter().find(|s| s.id == socket) {
                match s.offer(Outbound { seq: None, frame }) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        server_base::ops::metrics::SLOW_CONSUMER_CUTS
                            .fetch_add(1, Ordering::Relaxed);
                        let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                        dead = Some(s.id);
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => dead = Some(s.id),
                }
            }
            if let Some(d) = dead {
                inner.sockets.retain(|s| s.id != d);
            }
        }
    }

    /// Sends an ephemeral event to the sockets of the named devices (a call's
    /// MLS group, design D 6.2). A device with no socket skips it.
    pub fn send_to_devices(&self, key: &WsKey, devices: &[(Id, Id)], event: &protocol::Ephemeral) {
        let Some(frame) = to_frame(&ServerFrame::Ephemeral(event.clone())) else {
            return;
        };
        let Some(hub) = self.hub(key) else {
            return;
        };
        let wanted: HashSet<(&str, &str)> = devices
            .iter()
            .map(|(u, d)| (u.as_str(), d.as_str()))
            .collect();
        let mut inner = lock(&hub.inner);
        let mut dead = vec![];
        for s in inner
            .sockets
            .iter()
            .filter(|s| wanted.contains(&(s.user.as_str(), s.device.as_str())))
        {
            match s.offer(Outbound {
                seq: None,
                frame: frame.clone(),
            }) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    server_base::ops::metrics::SLOW_CONSUMER_CUTS.fetch_add(1, Ordering::Relaxed);
                    let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                    dead.push(s.id);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => dead.push(s.id),
            }
        }
        if !dead.is_empty() {
            inner.sockets.retain(|s| !dead.contains(&s.id));
        }
    }

    /// Sends a presence frame to every socket of the organisation that
    /// subscribed to `user`.
    pub fn deliver_presence(&self, org: &str, user: &str, active: bool) {
        let Some(frame) = to_frame(&ServerFrame::Ephemeral(protocol::Ephemeral::Presence {
            user: user.to_owned(),
            active,
        })) else {
            return;
        };
        let hubs: Vec<Arc<Hub>> = lock(&self.hubs)
            .iter()
            .filter(|(k, _)| k.org == org)
            .map(|(_, h)| h.clone())
            .collect();
        for hub in hubs {
            let mut inner = lock(&hub.inner);
            let mut dead = vec![];
            for s in inner
                .sockets
                .iter()
                .filter(|s| lock(&s.subs).contains(user))
            {
                match s.offer(Outbound {
                    seq: None,
                    frame: frame.clone(),
                }) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        server_base::ops::metrics::SLOW_CONSUMER_CUTS
                            .fetch_add(1, Ordering::Relaxed);
                        let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                        dead.push(s.id);
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => dead.push(s.id),
                }
            }
            if !dead.is_empty() {
                inner.sockets.retain(|s| !dead.contains(&s.id));
            }
        }
    }

    /// Where to tell that a person's or a device's access ended.
    pub fn set_access_cut(&self, cut: Arc<dyn AccessCut>) {
        let _ = self.cut.set(cut);
    }

    /// Closes every socket of `user` in the organisation with `code`.
    pub fn close_user(&self, org: &str, user: &str, code: u16) {
        if let Some(c) = self.cut.get() {
            c.user(org, user);
        }
        for (k, hub) in lock(&self.hubs).iter() {
            if k.org != org {
                continue;
            }
            for s in lock(&hub.inner).sockets.iter().filter(|s| s.user == user) {
                s.request_close(code);
            }
        }
    }

    /// Closes every socket on one workspace's event log.
    pub fn close_workspace(&self, key: &WsKey, code: u16) {
        if let Some(hub) = self.hub(key) {
            for s in lock(&hub.inner).sockets.iter() {
                s.request_close(code);
            }
        }
    }

    /// Closes the sockets of `user` on one workspace's event log.
    pub fn close_user_in(&self, key: &WsKey, user: &str, code: u16) {
        if let Some(hub) = self.hub(key) {
            for s in lock(&hub.inner).sockets.iter().filter(|s| s.user == user) {
                s.request_close(code);
            }
        }
    }

    /// Closes every socket opened by `device` in the organisation with `code`.
    pub fn close_device(&self, org: &str, device: &str, code: u16) {
        if let Some(c) = self.cut.get() {
            c.device(org, device);
        }
        for (k, hub) in lock(&self.hubs).iter() {
            if k.org != org {
                continue;
            }
            for s in lock(&hub.inner)
                .sockets
                .iter()
                .filter(|s| s.device == device)
            {
                s.request_close(code);
            }
        }
    }

    /// Frames queued for sockets right now (all workspaces).
    pub fn queue_depth(&self) -> usize {
        lock(&self.hubs)
            .values()
            .map(|h| {
                lock(&h.inner)
                    .sockets
                    .iter()
                    .map(|s| s.tx.max_capacity() - s.tx.capacity())
                    .sum::<usize>()
            })
            .sum()
    }

    /// Number of connected sockets (all workspaces).
    pub fn socket_count(&self) -> usize {
        lock(&self.hubs)
            .values()
            .map(|h| lock(&h.inner).sockets.len())
            .sum()
    }

    /// Asks every socket to close with `code` (graceful shutdown uses `4010`).
    pub fn close_all(&self, code: u16) {
        if let Some(c) = self.cut.get() {
            c.all();
        }
        self.closing.store(true, Ordering::Release);
        for hub in lock(&self.hubs).values() {
            for s in &lock(&hub.inner).sockets {
                s.request_close(code);
            }
        }
    }

    /// Whether `user` has at least one connected socket in the workspace.
    pub fn is_live(&self, key: &WsKey, user: &str) -> bool {
        self.hub(key)
            .is_some_and(|h| lock(&h.inner).sockets.iter().any(|s| s.user == user))
    }

    /// The devices (the empty id when a socket's device is unknown) that have
    /// a connected socket of `user` in the workspace.
    pub fn live_devices(&self, key: &WsKey, user: &str) -> Vec<Id> {
        self.hub(key).map_or_else(Vec::new, |h| {
            lock(&h.inner)
                .sockets
                .iter()
                .filter(|s| s.user == user)
                .map(|s| s.device.clone())
                .collect()
        })
    }

    fn hub(&self, key: &WsKey) -> Option<Arc<Hub>> {
        lock(&self.hubs).get(key).cloned()
    }
}

/// [`LiveUsers`] backed by the socket registry: `@here` reaches users with a
/// connected socket in the workspace at commit time.
pub struct FanoutLive {
    pub fanout: Arc<Fanout>,
    pub org: Id,
    /// Who counts as active (idle and away people do not).
    pub presence: Arc<dyn parla_server_ext::PresenceSource>,
}

impl LiveUsers for FanoutLive {
    fn is_live(&self, ws: &str, user: &str) -> bool {
        self.fanout.is_live(
            &WsKey {
                org: self.org.clone(),
                ws: ws.to_owned(),
            },
            user,
        )
    }

    fn is_active(&self, ws: &str, user: &str) -> bool {
        self.is_live(ws, user) && self.presence.is_active(&self.org, user)
    }
}

fn to_frame(frame: &ServerFrame) -> Option<Utf8Bytes> {
    serde_json::to_string(frame).ok().map(Utf8Bytes::from)
}

/// Adds the call's `roster` to a `call_started` or `call_updated` frame,
/// which are built from rows that know nothing of the in-memory groups.
fn with_roster(
    frame: Utf8Bytes,
    org: &str,
    rosters: &std::sync::OnceLock<Arc<dyn CallRosters>>,
    call: &str,
) -> Utf8Bytes {
    let Some(source) = rosters.get() else {
        return frame;
    };
    let roster = source.roster(org, call);
    if roster.is_empty() {
        return frame;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(frame.as_str()) else {
        return frame;
    };
    let Some(c) = v.get_mut("call").and_then(|c| c.as_object_mut()) else {
        return frame;
    };
    c.insert(
        "roster".into(),
        serde_json::to_value(roster).unwrap_or_default(),
    );
    Utf8Bytes::from(v.to_string())
}

/// Whether the frame of `kind` is the same for every viewer, so one
/// serialisation serves all recipients.
fn viewer_independent(kind: &str) -> bool {
    matches!(
        kind,
        "message_deleted"
            | "thread_updated"
            | "member_updated"
            | "group_updated"
            | "group_removed"
            | "user_groups_changed"
            | "conversation_removed"
    )
}

/// Message frames are shared until a message carries reactions: `me` then
/// differs per viewer.
fn shareable_unless_reacted(kind: &str) -> bool {
    matches!(kind, "message_posted" | "message_updated")
}

fn has_reactions(frame: &ServerFrame) -> bool {
    matches!(
        frame,
        ServerFrame::Event(DurableEvent {
            event: Event::MessagePosted { message } | Event::MessageUpdated { message },
            ..
        }) if !message.reactions.is_empty()
            || message.saved
            || message.forwarded.is_some()
            // A poll block carries the viewer's own votes.
            || message.content.as_ref().is_some_and(|c| c.blocks.iter().any(
                |b| matches!(b, protocol::Block::Unknown(v) if v["type"] == "poll")))
    )
}

impl Hub {
    /// Committed rows pushed by the bus. A gap before them is filled from
    /// the log by [`catch_up`](Self::catch_up).
    fn deliver_durable(&self, rows: &[EventRow]) {
        let Some(last) = rows.last().map(|r| r.seq) else {
            return;
        };
        {
            let mut inner = lock(&self.inner);
            if last <= inner.delivered {
                return;
            }
            if inner.sockets.is_empty() {
                inner.delivered = last;
                return;
            }
            if rows[0].seq <= inner.delivered + 1 {
                for row in rows {
                    if row.seq <= inner.delivered {
                        continue;
                    }
                    self.deliver_row(&mut inner, row);
                    inner.delivered = row.seq;
                }
                return;
            }
        }
        // Another committer has not published yet: take the log.
        self.catch_up(last);
    }

    /// A wake-up: rows up to `seq` exist. Reads those not yet delivered.
    fn wake(&self, seq: u64) {
        {
            let mut inner = lock(&self.inner);
            if seq <= inner.delivered {
                return;
            }
            if inner.sockets.is_empty() {
                inner.delivered = seq;
                return;
            }
        }
        self.catch_up(seq);
    }

    /// The one place gaps are filled: reads the log after the last delivered
    /// `seq` up to `upto`, a page at a time with the hub lock held only to
    /// deliver a page (never across a storage read), and delivers in `seq`
    /// order, skipping what was delivered already. Past the row cap the
    /// sockets are closed with `4008` to resume from the log themselves.
    fn catch_up(&self, upto: u64) {
        let mut read = 0usize;
        loop {
            let after = {
                let inner = lock(&self.inner);
                if inner.delivered >= upto || inner.sockets.is_empty() {
                    return;
                }
                inner.delivered
            };
            if read >= self.gap_max {
                let mut inner = lock(&self.inner);
                for s in &inner.sockets {
                    let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                }
                inner.sockets.clear();
                inner.delivered = inner.delivered.max(upto);
                return;
            }
            let page = match self.storage.events_raw(&self.ws, after, self.gap_page) {
                Ok(p) => p,
                Err(_) => {
                    // The log could not be read: the sockets reconnect and
                    // resume from what they have, rather than miss events.
                    let mut inner = lock(&self.inner);
                    for s in &inner.sockets {
                        let _ = s.close.send(Some(CLOSE_GOING_AWAY));
                    }
                    inner.sockets.clear();
                    return;
                }
            };
            // An empty page: nothing newer is visible yet (a committer has
            // not finished). Its own wake-up will come; nobody is cut off.
            let Some(last) = page.last().map(|r| r.seq) else {
                return;
            };
            read += page.len();
            let mut inner = lock(&self.inner);
            for row in &page {
                if row.seq <= inner.delivered {
                    continue;
                }
                self.deliver_row(&mut inner, row);
                inner.delivered = row.seq;
            }
            if last >= upto {
                return;
            }
        }
    }

    fn deliver_row(&self, inner: &mut HubInner, row: &EventRow) {
        let members: Option<HashSet<Id>> = match (&row.audience, &row.conversation) {
            (Audience::Conversation, Some(c)) => match self.storage.conversation_audience(c) {
                Ok(v) => Some(v.into_iter().collect()),
                Err(_) => Some(HashSet::new()),
            },
            (Audience::Conversation, None) => Some(HashSet::new()),
            _ => None,
        };
        // Guests whose date has passed hear nothing more and are cut off
        // (a failed lookup counts as expired: the client reconnects).
        let expired: Option<HashSet<Id>> = if inner
            .sockets
            .iter()
            .any(|s| s.expiring.load(Ordering::Relaxed))
        {
            server_store::sql(&*self.storage)
                .expired_members(&self.ws)
                .ok()
        } else {
            Some(HashSet::new())
        };
        let is_expired = |s: &Socket| {
            s.expiring.load(Ordering::Relaxed)
                && expired.as_ref().is_none_or(|e| e.contains(&s.user))
        };
        for s in inner.sockets.iter().filter(|s| is_expired(s)) {
            let _ = s.close.send(Some(protocol::CLOSE_TOKEN_REVOKED));
        }
        inner.sockets.retain(|s| !is_expired(s));
        // Frames that differ per viewer: guests see member changes only in
        // their scope; saved messages carry the viewer's own flag.
        let guests: Option<HashSet<Id>> = if row.kind == "member_updated" {
            server_store::sql(&*self.storage).guest_users(&self.ws).ok()
        } else {
            Some(HashSet::new())
        };
        let guest_view = |s: &Socket| guests.as_ref().is_none_or(|g| g.contains(&s.user));
        let saved_by_someone = row.kind == "message_updated"
            && match (
                &row.conversation,
                row.payload.get("ts").and_then(|t| t.as_u64()),
            ) {
                (Some(c), Some(ts)) => server_store::sql(&*self.storage)
                    .message_saved_by_anyone(c, ts)
                    .unwrap_or(true),
                _ => true,
            };
        let wanted = |s: &Socket| {
            s.scope
                .as_deref()
                .is_none_or(|sc| server_base::auth::scopes::hears(sc, &row.kind))
                && match &row.audience {
                    Audience::Workspace => true,
                    Audience::User(u) => &s.user == u,
                    Audience::Conversation => members.as_ref().is_some_and(|m| m.contains(&s.user)),
                }
        };
        let mut shared = viewer_independent(&row.kind);
        let maybe_shared = shareable_unless_reacted(&row.kind) && !saved_by_someone;
        let mut shared_frame: Option<Option<Utf8Bytes>> = None;
        // Keyed by viewer and, where the frame depends on it, by whether the
        // socket holds the `admin` scope and, without it, is a token's.
        let mut per_user: HashMap<(Id, bool, bool), Option<Utf8Bytes>> = HashMap::new();
        let by_scope = row.kind == "policies_changed";
        // A socket with named scopes is a token's.
        let key = |s: &Socket| {
            let token = by_scope && !s.admin && s.scope.is_some();
            (s.user.clone(), s.admin || !by_scope, token)
        };
        let mut dead: Vec<u64> = vec![];
        // A change made by a request that names its connection is not echoed
        // to that connection (`draft_changed`, protocol 9.6).
        let origin = (row.kind == "draft_changed")
            .then(|| row.payload.get("_origin").and_then(|o| o.as_str()))
            .flatten();
        for s in inner.sockets.iter().filter(|s| wanted(s)) {
            if origin.is_some() && lock(&s.conn).as_deref() == origin {
                continue;
            }
            let build = |s: &Socket| -> Option<(Utf8Bytes, bool)> {
                let mut v = self
                    .storage
                    .frames(&self.ws, &s.user, std::slice::from_ref(row))
                    .ok()?;
                if by_scope && !s.admin {
                    server_store::sql(&*self.storage)
                        .unscoped_policies(&self.ws, &s.user, s.scope.is_some(), &mut v)
                        .ok()?;
                }
                let frame = ServerFrame::Event(v.pop()?);
                let per_viewer = has_reactions(&frame);
                let bytes = to_frame(&frame)?;
                let bytes = match &frame {
                    ServerFrame::Event(DurableEvent {
                        event: Event::CallStarted { call } | Event::CallUpdated { call },
                        ..
                    }) => with_roster(bytes, &self.org, &self.rosters, &call.id),
                    _ => bytes,
                };
                Some((bytes, per_viewer))
            };
            let frame = if row.kind == "member_updated" && guest_view(s) {
                per_user
                    .entry(key(s))
                    .or_insert_with(|| build(s).map(|(f, _)| f))
                    .clone()
            } else if shared {
                shared_frame
                    .get_or_insert_with(|| build(s).map(|(f, _)| f))
                    .clone()
            } else if maybe_shared && shared_frame.is_none() && per_user.is_empty() {
                // The first viewer decides whether the frame can be shared.
                match build(s) {
                    Some((f, false)) => {
                        shared = true;
                        shared_frame = Some(Some(f.clone()));
                        Some(f)
                    }
                    Some((f, true)) => {
                        per_user.insert(key(s), Some(f.clone()));
                        Some(f)
                    }
                    None => {
                        per_user.insert(key(s), None);
                        None
                    }
                }
            } else {
                per_user
                    .entry(key(s))
                    .or_insert_with(|| build(s).map(|(f, _)| f))
                    .clone()
            };
            let Some(frame) = frame else { continue };
            match s.offer(Outbound {
                seq: Some(row.seq),
                frame,
            }) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    server_base::ops::metrics::SLOW_CONSUMER_CUTS.fetch_add(1, Ordering::Relaxed);
                    let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                    dead.push(s.id);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => dead.push(s.id),
            }
        }
        if !dead.is_empty() {
            inner.sockets.retain(|s| !dead.contains(&s.id));
        }
    }

    fn deliver_ephemeral(
        &self,
        audience: &[Id],
        exclude: Option<&Id>,
        event: &protocol::Ephemeral,
    ) {
        let Some(frame) = to_frame(&ServerFrame::Ephemeral(event.clone())) else {
            return;
        };
        let mut inner = lock(&self.inner);
        let mut dead = vec![];
        for s in inner
            .sockets
            .iter()
            .filter(|s| audience.contains(&s.user) && Some(&s.user) != exclude)
        {
            match s.offer(Outbound {
                seq: None,
                frame: frame.clone(),
            }) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    server_base::ops::metrics::SLOW_CONSUMER_CUTS.fetch_add(1, Ordering::Relaxed);
                    let _ = s.close.send(Some(CLOSE_SLOW_CONSUMER));
                    dead.push(s.id);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => dead.push(s.id),
            }
        }
        if !dead.is_empty() {
            inner.sockets.retain(|s| !dead.contains(&s.id));
        }
    }
}

impl parla_server_ext::PresenceSink for Fanout {
    fn changed(&self, org: &str, user: &str, active: bool) {
        self.deliver_presence(org, user, active);
    }
}

impl parla_server_ext::BusSink<BusMessage> for Fanout {
    fn deliver(&self, msg: &BusMessage) {
        match msg {
            BusMessage::Durable { key, rows } => {
                if let Some(h) = self.hub(key) {
                    h.deliver_durable(rows);
                }
            }
            BusMessage::Wake { key, seq } => {
                if let Some(h) = self.hub(key) {
                    h.wake(*seq);
                }
            }
            BusMessage::Ephemeral {
                key,
                audience,
                exclude,
                event,
            } => {
                if let Some(h) = self.hub(key) {
                    h.deliver_ephemeral(audience, exclude.as_ref(), event);
                }
            }
        }
    }
}
