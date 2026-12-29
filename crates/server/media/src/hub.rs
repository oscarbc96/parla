//! The relay: tickets, rooms, sessions, limits and the departure rule
//! (spec 8.6.3 to 8.6.9). Everything lives in memory; nothing is stored.
//!
//! No polling and no idle timers: a session is driven by its socket, the
//! limits are token buckets computed from the clock when a packet arrives,
//! and the one deadline (the twenty second departure rule) is a single
//! armed sleep to the earliest pending departure, absent when none is
//! pending.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::Engine;
use bytes::Bytes;
use parla_server_ext::{
    BoxFuture, MediaAccess, MediaError, MediaJoin, MediaJoinRequest, MediaLimits, MediaRights,
    MediaServer, MediaSink, MediaTransport,
};
use protocol::{CLOSE_MEDIA_ENDED, CLOSE_MEDIA_LIMIT};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc, watch};
use videocall_types::protos::meeting_packet::meeting_packet::MeetingEventType;

use crate::filter::{self, Dropped, Kind, Sender, Verdict};
use server_store::Clock;

/// The waits between the questions about a person's rights while the
/// signalling side cannot answer. The sessions are cut after the last.
const RIGHTS_RETRY: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];

/// `rights` with nothing to send, while nobody can say what they are.
fn withheld(rights: MediaRights) -> MediaRights {
    MediaRights {
        publish: false,
        screen: false,
        audience: rights.audience,
    }
}

/// How long a ticket lives, microseconds.
pub const TICKET_TTL_US: u64 = 60_000_000;
/// How long a person stays in a call after their last media session ended,
/// microseconds.
pub const DEPARTURE_US: u64 = 20_000_000;
/// Tickets waiting to be spent, at most (a bound on memory).
const MAX_TICKETS: usize = 20_000;
/// Tickets one organisation may have waiting, at most.
pub const TICKETS_PER_ORG: usize = 2_000;
/// Every session from one client address together sends at most this many
/// senders' bitrate (an office behind one address holds a call; one machine
/// does not multiply its sessions).
const ADDRESS_SENDERS: u32 = 10;
/// How often a call that is not end-to-end encrypted is asked again whether
/// it is, at most, microseconds (checked when a packet arrives).
const SFRAME_RECHECK_US: u64 = 100_000;
/// Keyframe requests one session may make in a second.
const KEYFRAMES_PER_SECOND: usize = 2;
/// Keyframe requests the whole audience of a webinar may make of one sender
/// and stream in a second (P 9.5.5): 500 joins do not flood a speaker.
const AUDIENCE_KEYFRAMES_PER_SECOND: usize = 2;
/// Control packets (P 9.5.4) one person sends in a second, and the burst
/// above it: pointers at 30 a second plus remote input.
const CONTROL_PER_SECOND: f64 = 60.0;
const CONTROL_BURST: f64 = 120.0;
/// Drops in a second at one receiver that make the server tell the sender.
const CONGESTION_DROPS: u32 = 5;
const SECOND_US: u64 = 1_000_000;

/// Where the WebTransport listener binds and which certificate it shows.
#[derive(Clone, Debug)]
pub struct WtConfig {
    pub listen: SocketAddr,
    /// PEM files; read again when they change on disk (checked when a client
    /// connects, never on a timer).
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
    /// The public address of the listener, `https://host:port`. Empty: the
    /// organisation's host and the bound port.
    pub url: String,
}

/// The relay's configuration (spec 8.6.9; the defaults are the spec's).
#[derive(Clone, Debug)]
pub struct RelayConfig {
    pub max_people: u32,
    pub max_video: u32,
    pub max_screen: u32,
    pub max_sessions_per_person: u32,
    pub max_bitrate_kbps: u32,
    /// All senders of one call together; `None` is no cap.
    pub call_bitrate_kbps: Option<u32>,
    /// All calls of one organisation together; `None` is no cap.
    pub org_bitrate_kbps: Option<u32>,
    pub max_packet_bytes: usize,
    /// Packets an outgoing queue holds.
    pub queue: usize,
    pub webtransport: Option<WtConfig>,
    /// Attendees of one webinar, members and guests (P 9.5.5).
    pub webinar_attendees: u32,
}

pub const HARD_PEOPLE: u32 = 100;
pub const HARD_VIDEO: u32 = 16;
pub const HARD_SCREEN: u32 = 4;
pub const HARD_BITRATE_KBPS: u32 = 8_000;
pub const HARD_PACKET_BYTES: usize = 4 * 1024 * 1024;
pub const HARD_ATTENDEES: u32 = server_store::HARD_ATTENDEES;

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            max_people: 50,
            max_video: 9,
            max_screen: 2,
            max_sessions_per_person: 3,
            max_bitrate_kbps: 2_500,
            call_bitrate_kbps: None,
            org_bitrate_kbps: None,
            max_packet_bytes: 1024 * 1024,
            queue: 64,
            webtransport: None,
            webinar_attendees: 500,
        }
    }
}

impl RelayConfig {
    /// The values the hard caps allow.
    fn clamped(mut self) -> Self {
        self.max_people = self.max_people.clamp(1, HARD_PEOPLE);
        self.max_video = self.max_video.min(HARD_VIDEO);
        self.max_screen = self.max_screen.min(HARD_SCREEN);
        self.max_sessions_per_person = self.max_sessions_per_person.clamp(1, 3);
        self.max_bitrate_kbps = self.max_bitrate_kbps.clamp(1, HARD_BITRATE_KBPS);
        self.max_packet_bytes = self.max_packet_bytes.clamp(1024, HARD_PACKET_BYTES);
        self.queue = self.queue.clamp(1, 1024);
        self.webinar_attendees = self.webinar_attendees.clamp(1, HARD_ATTENDEES);
        self
    }

    /// What a webinar is held to: the stage is the call limit.
    pub fn webinar_limits(&self) -> server_store::WebinarLimits {
        server_store::WebinarLimits {
            stage: self.max_people,
            attendees: self.webinar_attendees,
        }
    }
}

/// Bitrate caps of one organisation (the limits seam, per organisation).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrgCaps {
    pub call_kbps: Option<u32>,
    pub org_kbps: Option<u32>,
}

/// What the relay counted since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub sessions: u64,
    pub rooms: u64,
    pub forwarded: u64,
    pub dropped: u64,
    pub spoofed: u64,
    pub over_rate: u64,
    pub over_cap: u64,
    pub queue_drops: u64,
    /// Packets dropped because the sender has no right to send them (a
    /// webinar attendee's media, a viewer's screen).
    pub no_right: u64,
    pub tickets_issued: u64,
    pub tickets_spent: u64,
    pub tickets_refused: u64,
}

#[derive(Default)]
struct Counters {
    forwarded: AtomicU64,
    dropped: AtomicU64,
    spoofed: AtomicU64,
    over_rate: AtomicU64,
    over_cap: AtomicU64,
    queue_drops: AtomicU64,
    no_right: AtomicU64,
    issued: AtomicU64,
    spent: AtomicU64,
    refused: AtomicU64,
}

fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

// ---------------------------------------------------------------- tickets

/// What a ticket stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketData {
    pub org: String,
    pub room: String,
    pub user: String,
    pub device: String,
    pub rights: MediaRights,
    pub expires_us: u64,
}

/// Watches whether the access behind one connection still stands: done, with
/// the code to close it with, once that has ended. Nothing runs before the
/// connection is served.
pub type Access = BoxFuture<'static, u16>;

/// A ticket nobody spent yet.
struct Waiting {
    data: TicketData,
    access: Option<Access>,
}

type Digest32 = [u8; 32];

#[derive(Default)]
struct Tickets {
    map: HashMap<Digest32, Waiting>,
    by_expiry: BTreeSet<(u64, Digest32)>,
    /// Tickets waiting, per organisation (absent at zero).
    per_org: HashMap<String, usize>,
}

impl Tickets {
    fn purge(&mut self, now: u64) {
        while let Some(&(exp, d)) = self.by_expiry.first() {
            if exp > now {
                break;
            }
            self.by_expiry.pop_first();
            if let Some(t) = self.map.remove(&d) {
                self.release(&t.data.org);
            }
        }
    }

    fn release(&mut self, org: &str) {
        if let Some(n) = self.per_org.get_mut(org) {
            *n -= 1;
            if *n == 0 {
                self.per_org.remove(org);
            }
        }
    }
}

fn digest(ticket: &str) -> Digest32 {
    Sha256::digest(ticket.as_bytes()).into()
}

// ---------------------------------------------------------------- buckets

/// A token bucket in bytes, filled from the clock.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    last_us: u64,
}

impl Bucket {
    fn new(kbps: u32, now: u64) -> Self {
        Self {
            tokens: f64::from(kbps) * 125.0,
            last_us: now,
        }
    }

    /// Takes `n` bytes. With `soft` the bucket may go into debt, down to one
    /// second's worth and no further: audio is the last thing dropped, but
    /// it is dropped.
    fn take(&mut self, n: usize, now: u64, kbps: u32, soft: bool) -> bool {
        let rate = f64::from(kbps) * 125.0;
        let dt = now.saturating_sub(self.last_us) as f64 / SECOND_US as f64;
        self.last_us = self.last_us.max(now);
        self.tokens = (self.tokens + dt * rate).min(rate);
        let n = n as f64;
        if self.tokens >= n || (soft && self.tokens - n >= -rate) {
            self.tokens -= n;
            true
        } else {
            false
        }
    }
}

/// A token bucket in packets, filled from the clock.
#[derive(Clone, Copy, Debug)]
struct Packets {
    tokens: f64,
    last_us: u64,
}

impl Packets {
    fn new(burst: f64, now: u64) -> Self {
        Self {
            tokens: burst,
            last_us: now,
        }
    }

    fn take(&mut self, now: u64, rate: f64, burst: f64) -> bool {
        let dt = now.saturating_sub(self.last_us) as f64 / SECOND_US as f64;
        self.last_us = self.last_us.max(now);
        self.tokens = (self.tokens + dt * rate).min(burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// A bucket several sessions share (one person's, one address's, one
/// organisation's). It lives as long as a session or room holds it.
type Shared = Arc<Mutex<Bucket>>;

/// Shared buckets by key, held weakly: an entry whose last holder went is
/// dead and is swept when the map has doubled since the last sweep, so the
/// map stays within twice the live entries.
struct Pool<K> {
    map: HashMap<K, std::sync::Weak<Mutex<Bucket>>>,
    sweep_at: usize,
}

impl<K: std::hash::Hash + Eq> Default for Pool<K> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            sweep_at: 64,
        }
    }
}

impl<K: std::hash::Hash + Eq> Pool<K> {
    fn get(&mut self, key: K, make: impl FnOnce() -> Bucket) -> Shared {
        if let Some(b) = self.map.get(&key).and_then(std::sync::Weak::upgrade) {
            return b;
        }
        if self.map.len() >= self.sweep_at {
            self.map.retain(|_, w| w.strong_count() > 0);
            self.sweep_at = (self.map.len() * 2).max(64);
        }
        let b = Arc::new(Mutex::new(make()));
        self.map.insert(key, Arc::downgrade(&b));
        b
    }
}

#[derive(Default)]
struct Pools {
    /// Per person of an organisation, all their sessions together.
    people: Pool<(String, String)>,
    /// Per client address, every session from it.
    addrs: Pool<String>,
    /// Per organisation, when it has a cap.
    orgs: Pool<String>,
}

// ----------------------------------------------------------------- rooms

#[derive(Default)]
struct Drops {
    window_us: u64,
    n: u32,
    notified_us: u64,
}

struct Sess {
    user: String,
    device: String,
    publish: bool,
    screen: bool,
    /// A webinar attendee: receives, never sends media (P 9.5.5).
    audience: bool,
    tx: mpsc::Sender<Bytes>,
    close: watch::Sender<Option<u16>>,
    bucket: Bucket,
    /// The person's bucket, shared by their sessions.
    person: Shared,
    /// The client address's bucket, when the address is known.
    addr: Option<Shared>,
    keyframes: [u64; KEYFRAMES_PER_SECOND],
    /// Drops at this receiver, by the session of the sender.
    drops: HashMap<u64, Drops>,
}

struct Room {
    sessions: BTreeMap<u64, Sess>,
    /// People whose last session ended, with the time they are gone.
    departing: HashMap<String, u64>,
    video: HashSet<String>,
    screen: HashSet<String>,
    bucket: Option<Bucket>,
    /// The organisation's bucket, when it has a cap.
    org_bucket: Option<Shared>,
    /// Control packets per person, all their sessions together.
    control: HashMap<String, Packets>,
    /// The call is end-to-end encrypted (once seen, for the room's life).
    sframe: bool,
    /// When `sframe` was last asked of the call groups.
    sframe_checked_us: u64,
    /// The live rights of each person in the room (sessions or departing):
    /// a role change sets them, and a session opened later with an older
    /// ticket gets them too.
    rights: HashMap<String, MediaRights>,
    /// Keyframe requests of the whole audience per named sender and stream
    /// (`true` for the screen), the last two times.
    audience_keyframes: HashMap<(String, bool), [u64; AUDIENCE_KEYFRAMES_PER_SECOND]>,
    /// Who is waited for to leave ([`Relay::until_gone`]): the end of the
    /// sender, with the person or the room, tells the waiting side.
    stays: HashMap<String, watch::Sender<()>>,
}

impl Room {
    fn people(&self) -> HashSet<&str> {
        self.sessions
            .values()
            .map(|s| s.user.as_str())
            .chain(self.departing.keys().map(String::as_str))
            .collect()
    }

    fn is_audience(&self, user: &str) -> bool {
        self.rights.get(user).is_some_and(|r| r.audience)
    }

    /// People on the stage (everyone, in a meeting) and in the audience.
    fn counts(&self) -> (usize, usize) {
        let people = self.people();
        let audience = people.iter().filter(|u| self.is_audience(u)).count();
        (people.len() - audience, audience)
    }

    /// A person leaves the room: their rights and the audience's keyframe
    /// budget for them go.
    fn forget(&mut self, user: &str) {
        self.rights.remove(user);
        self.stays.remove(user);
        self.audience_keyframes.retain(|(u, _), _| u != user);
    }

    fn has_session(&self, user: &str) -> bool {
        self.sessions.values().any(|s| s.user == user)
    }

    fn broadcast(&self, except: Option<u64>, p: &Bytes) {
        for (id, s) in &self.sessions {
            if Some(*id) != except {
                let _ = s.tx.try_send(p.clone());
            }
        }
    }
}

type RoomKey = (String, String);
type RoomRef = Arc<Mutex<Room>>;

/// The rooms and the departure deadlines. A packet takes this for reading,
/// only to find its room, and then locks that room alone: one busy call
/// never holds up another. Everything that adds or removes sessions or rooms
/// takes it for writing.
#[derive(Default)]
struct State {
    rooms: HashMap<RoomKey, RoomRef>,
    /// Pending departures, earliest first.
    deadlines: BTreeSet<(u64, String, String, String)>,
    next_session: u64,
}

impl State {
    /// Drops a room nobody is in or about to leave.
    fn tidy(&mut self, key: &RoomKey) {
        let empty = self.rooms.get(key).is_some_and(|r| {
            let r = lock(r);
            r.sessions.is_empty() && r.departing.is_empty()
        });
        if empty {
            self.rooms.remove(key);
        }
    }

    /// Takes `user` out of a room: closes their sessions with `code`, tells
    /// the others. True when they were there.
    fn drop_user(&mut self, key: &RoomKey, user: &str, code: u16) -> bool {
        let Some(room) = self.rooms.get(key).cloned() else {
            return false;
        };
        let was_there = {
            let mut room = lock(&room);
            let ids: Vec<u64> = room
                .sessions
                .iter()
                .filter(|(_, s)| s.user == user)
                .map(|(id, _)| *id)
                .collect();
            let was_departing = room.departing.remove(user);
            if let Some(at) = was_departing {
                self.deadlines
                    .remove(&(at, key.0.clone(), key.1.clone(), user.to_owned()));
            }
            for id in &ids {
                if let Some(s) = room.sessions.remove(id) {
                    s.close.send_replace(Some(code));
                }
            }
            for s in room.sessions.values_mut() {
                for id in &ids {
                    s.drops.remove(id);
                }
            }
            let was_there = !ids.is_empty() || was_departing.is_some();
            if was_there {
                room.video.remove(user);
                room.screen.remove(user);
                room.control.remove(user);
                let audience = room.is_audience(user);
                room.forget(user);
                // Nobody hears of an attendee coming or going (P 9.5.5).
                if !audience {
                    let n = room.counts().0 as i64;
                    room.broadcast(
                        None,
                        &filter::meeting(MeetingEventType::PARTICIPANT_LEFT, &key.1, user, n),
                    );
                }
            }
            was_there
        };
        self.tidy(key);
        was_there
    }
}

/// A session of a transport: the packets for it, and when to stop.
pub struct Attached {
    pub session: u64,
    pub packets: mpsc::Receiver<Bytes>,
    pub close: watch::Receiver<Option<u16>>,
}

/// What the deadline pass tells the signalling side.
enum Report {
    Left(String, String, String),
    Empty(String, String),
}

// ----------------------------------------------------------------- relay

/// The built-in media server: the relay inside the process.
pub struct Relay {
    pub(super) cfg: RelayConfig,
    clock: Arc<dyn Clock>,
    tickets: Mutex<Tickets>,
    state: RwLock<State>,
    pools: Mutex<Pools>,
    caps: RwLock<HashMap<String, OrgCaps>>,
    sink: RwLock<Option<Arc<dyn MediaSink>>>,
    wake: Notify,
    started: std::sync::Once,
    counters: Counters,
    /// The port the WebTransport listener is bound to, once it is.
    wt_port: RwLock<Option<u16>>,
    /// The call groups, when end-to-end encryption is wired in: a call with a
    /// group drops media that is not SFrame (design D 9).
    e2ee: RwLock<Option<Arc<dyn E2eeGate>>>,
}

/// Whether a call has end-to-end encryption on (design D 9): the one thing
/// the relay asks of the call key groups.
pub trait E2eeGate: Send + Sync {
    fn on(&self, org: &str, call: &str) -> bool;
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn read<T>(m: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    m.read().unwrap_or_else(|p| p.into_inner())
}

fn write<T>(m: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    m.write().unwrap_or_else(|p| p.into_inner())
}

impl Relay {
    pub fn new(cfg: RelayConfig, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            cfg: cfg.clamped(),
            clock,
            tickets: Mutex::default(),
            state: RwLock::default(),
            pools: Mutex::default(),
            caps: RwLock::default(),
            sink: RwLock::new(None),
            wake: Notify::new(),
            started: std::sync::Once::new(),
            counters: Counters::default(),
            wt_port: RwLock::new(None),
            e2ee: RwLock::new(None),
        })
    }

    /// Wires the call groups in (the server does, once at start).
    pub fn set_e2ee(&self, groups: Arc<dyn E2eeGate>) {
        *write(&self.e2ee) = Some(groups);
    }

    fn e2ee_on(&self, org: &str, room: &str) -> bool {
        read(&self.e2ee).as_ref().is_some_and(|g| g.on(org, room))
    }

    pub fn config(&self) -> &RelayConfig {
        &self.cfg
    }

    pub fn now_us(&self) -> u64 {
        self.clock.now_us()
    }

    /// Sets the caps of one organisation (the limits seam), or lifts them.
    pub fn set_org_caps(&self, org: &str, caps: OrgCaps) {
        if caps == OrgCaps::default() {
            write(&self.caps).remove(org);
        } else {
            write(&self.caps).insert(org.to_owned(), caps);
        }
    }

    fn caps_of(&self, org: &str) -> OrgCaps {
        read(&self.caps).get(org).copied().unwrap_or(OrgCaps {
            call_kbps: self.cfg.call_bitrate_kbps,
            org_kbps: self.cfg.org_bitrate_kbps,
        })
    }

    /// The bitrate all sessions from one client address share.
    fn address_kbps(&self) -> u32 {
        self.cfg.max_bitrate_kbps.saturating_mul(ADDRESS_SENDERS)
    }

    pub fn stats(&self) -> Stats {
        let (sessions, rooms) = {
            let st = read(&self.state);
            (
                st.rooms
                    .values()
                    .map(|r| lock(r).sessions.len() as u64)
                    .sum(),
                st.rooms.len() as u64,
            )
        };
        let c = &self.counters;
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        Stats {
            sessions,
            rooms,
            forwarded: get(&c.forwarded),
            dropped: get(&c.dropped),
            spoofed: get(&c.spoofed),
            over_rate: get(&c.over_rate),
            over_cap: get(&c.over_cap),
            queue_drops: get(&c.queue_drops),
            no_right: get(&c.no_right),
            tickets_issued: get(&c.issued),
            tickets_spent: get(&c.spent),
            tickets_refused: get(&c.refused),
        }
    }

    pub(super) fn set_wt_port(&self, port: u16) {
        *write(&self.wt_port) = Some(port);
    }

    /// The UDP port WebTransport listens on, when it is on.
    pub fn wt_port(&self) -> Option<u16> {
        *read(&self.wt_port)
    }

    fn sink(&self) -> Option<Arc<dyn MediaSink>> {
        read(&self.sink).clone()
    }

    /// What `user` may do in the call now, as the signalling side sees it;
    /// `None` when they are no longer in it, an error when it could not say.
    /// `held` is what their ticket or
    /// session has (and the answer when nothing is attached to ask).
    pub(super) async fn current_rights(
        &self,
        org: &str,
        room: &str,
        user: &str,
        held: MediaRights,
    ) -> Result<Option<MediaRights>, MediaError> {
        match self.sink() {
            Some(s) => s.try_rights(org, room, user, held).await,
            None => Ok(Some(held)),
        }
    }

    /// The rights the relay holds `user` to in the room, when they are there.
    pub(super) fn live_rights(&self, org: &str, room: &str, user: &str) -> Option<MediaRights> {
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let r = read(&self.state).rooms.get(&key).cloned()?;
        lock(&r).rights.get(user).copied()
    }

    /// Brings the person's live sessions to the rights the signalling side
    /// gives them now, and cuts them when it gives none. Every role change
    /// calls this after its commit, and a session once it is open.
    ///
    /// Calls that overlap may write an older answer over a newer one, so a
    /// call that wrote reads again, and ends only on an answer the sessions
    /// already hold: the last to write is the one that checks it.
    ///
    /// When the signalling side cannot say, the person sends nothing until it
    /// can, and is asked about again after each of [`RIGHTS_RETRY`]. After the
    /// last one the sessions are cut: the client may come back, and a person
    /// who does not leaves the call after the usual twenty seconds.
    pub async fn settle_rights(&self, org: &str, room: &str, user: &str) {
        let mut tries = RIGHTS_RETRY.iter();
        // What the person had before a failed answer withheld it.
        let mut before: Option<MediaRights> = None;
        while let Some(live) = self.live_rights(org, room, user) {
            let held = before.filter(|b| withheld(*b) == live).unwrap_or(live);
            match self.current_rights(org, room, user, held).await {
                Ok(None) => {
                    self.cut(org, room, user);
                    break;
                }
                Ok(Some(now)) if now == live => break,
                Ok(Some(now)) => {
                    if !self.set_rights(org, room, user, now) {
                        break;
                    }
                }
                Err(_) => {
                    let Some(wait) = tries.next() else {
                        self.cut_for_now(org, room, user, Some(held));
                        break;
                    };
                    before = Some(held);
                    if withheld(held) != live && !self.set_rights(org, room, user, withheld(held)) {
                        break;
                    }
                    tokio::time::sleep(*wait).await;
                }
            }
        }
    }

    /// Ends when the person is no longer in the room: they left, were removed,
    /// the call ended or the server stops. `None` when they are not there now.
    pub fn until_gone(
        &self,
        org: &str,
        room: &str,
        user: &str,
    ) -> Option<impl Future<Output = ()> + Send + 'static> {
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let r = read(&self.state).rooms.get(&key).cloned()?;
        let mut r = lock(&r);
        if !r.rights.contains_key(user) {
            return None;
        }
        let mut gone = r
            .stays
            .entry(user.to_owned())
            .or_insert_with(|| watch::channel(()).0)
            .subscribe();
        Some(async move { while gone.changed().await.is_ok() {} })
    }

    /// Gives the person's live sessions the screen back, when the signalling
    /// side now allows it to someone it refused it to because it could not
    /// tell. It never cuts a session or changes a role: an answer that says
    /// anything else, or rights that changed while it was on its way, belong
    /// to a role change, which settles them itself. The setting has no such
    /// change behind it, so it is asked once more after the screen is given,
    /// and the screen is taken back unless the answer still allows it.
    pub async fn restore_screen(&self, org: &str, room: &str, user: &str) {
        let Some(held) = self.live_rights(org, room, user) else {
            return;
        };
        let whole = MediaRights {
            screen: true,
            ..held
        };
        if self.current_rights(org, room, user, held).await != Ok(Some(whole))
            || !self.change_rights(org, room, user, Some(held), whole)
        {
            return;
        }
        if self.current_rights(org, room, user, whole).await != Ok(Some(whole)) {
            self.change_rights(org, room, user, Some(whole), held);
        }
    }

    // ------------------------------------------------------------ tickets

    /// Issues a ticket: opaque, random, single use, sixty seconds. One
    /// organisation holds at most [`TICKETS_PER_ORG`] of the waiting ones.
    pub fn issue(&self, req: &MediaJoinRequest<'_>) -> Result<(String, u64), MediaError> {
        let now = self.clock.now_us();
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| MediaError::Failed(e.to_string()))?;
        let ticket = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
        let expires_us = now + TICKET_TTL_US;
        let d = digest(&ticket);
        let mut t = lock(&self.tickets);
        t.purge(now);
        if t.map.len() >= MAX_TICKETS {
            return Err(MediaError::Failed("too many tickets are waiting".into()));
        }
        let held = t.per_org.get(req.org).copied().unwrap_or(0);
        if held >= TICKETS_PER_ORG {
            return Err(MediaError::Failed(
                "too many tickets of the organisation are waiting".into(),
            ));
        }
        t.per_org.insert(req.org.to_owned(), held + 1);
        t.map.insert(
            d,
            Waiting {
                data: TicketData {
                    org: req.org.to_owned(),
                    room: req.room.to_owned(),
                    user: req.user.to_owned(),
                    device: req.device.to_owned(),
                    rights: req.rights,
                    expires_us,
                },
                access: None,
            },
        );
        t.by_expiry.insert((expires_us, d));
        bump(&self.counters.issued);
        Ok((ticket, expires_us))
    }

    /// The connection that spends `ticket` ends when `access` does. Without it
    /// only a notice ends it (a guest from a link has no account to check).
    pub fn watch(&self, ticket: &str, access: Access) {
        if let Some(t) = lock(&self.tickets).map.get_mut(&digest(ticket)) {
            t.access = Some(access);
        }
    }

    /// Spends a ticket. `None` when it is unknown, already spent or expired.
    pub fn redeem(&self, ticket: &str) -> Option<TicketData> {
        self.redeem_watched(ticket).map(|(data, _)| data)
    }

    /// [`redeem`](Self::redeem), with what [`watch`](Self::watch) gave it.
    pub(super) fn redeem_watched(&self, ticket: &str) -> Option<(TicketData, Option<Access>)> {
        let now = self.clock.now_us();
        let d = digest(ticket);
        let mut t = lock(&self.tickets);
        t.purge(now);
        let spent = t.map.remove(&d);
        if let Some(x) = &spent {
            t.by_expiry.remove(&(x.data.expires_us, d));
            t.release(&x.data.org);
            bump(&self.counters.spent);
        } else {
            bump(&self.counters.refused);
        }
        spent
            .filter(|x| x.data.expires_us > now)
            .map(|x| (x.data, x.access))
    }

    // ----------------------------------------------------------- sessions

    /// Opens a session for a spent ticket. `Err` is the close code.
    pub fn open_session(&self, t: &TicketData) -> Result<Attached, u16> {
        self.open_session_from(t, None)
    }

    /// [`open_session`](Self::open_session) for a connection from `addr`
    /// (the client address key, as the rate limits key it): the sessions of
    /// one address share a bitrate.
    pub fn open_session_from(&self, t: &TicketData, addr: Option<&str>) -> Result<Attached, u16> {
        let now = self.clock.now_us();
        let key: RoomKey = (t.org.clone(), t.room.clone());
        let caps = self.caps_of(&t.org);
        let sframe = self.e2ee_on(&t.org, &t.room);
        let (person, addr_bucket, org_bucket) = {
            let mut p = lock(&self.pools);
            let person = p.people.get((t.org.clone(), t.user.clone()), || {
                Bucket::new(self.cfg.max_bitrate_kbps, now)
            });
            let addr_bucket = addr.filter(|a| !a.is_empty() && *a != "unknown").map(|a| {
                p.addrs
                    .get(a.to_owned(), || Bucket::new(self.address_kbps(), now))
            });
            let org_bucket = caps
                .org_kbps
                .map(|k| p.orgs.get(t.org.clone(), || Bucket::new(k, now)));
            (person, addr_bucket, org_bucket)
        };
        let mut st = write(&self.state);
        let st = &mut *st;
        let room = st
            .rooms
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(Mutex::new(Room {
                    sessions: BTreeMap::new(),
                    departing: HashMap::new(),
                    video: HashSet::new(),
                    screen: HashSet::new(),
                    bucket: caps.call_kbps.map(|k| Bucket::new(k, now)),
                    org_bucket: None,
                    control: HashMap::new(),
                    sframe: false,
                    sframe_checked_us: now,
                    rights: HashMap::new(),
                    audience_keyframes: HashMap::new(),
                    stays: HashMap::new(),
                }))
            })
            .clone();
        let mut room = lock(&room);
        room.sframe |= sframe;
        room.sframe_checked_us = now;
        if room.org_bucket.is_none() {
            room.org_bucket = org_bucket;
        }
        // One session per device: a reconnect replaces the one it outlived.
        let old: Vec<u64> = room
            .sessions
            .iter()
            .filter(|(_, s)| s.user == t.user && s.device == t.device)
            .map(|(id, _)| *id)
            .collect();
        for id in old {
            if let Some(s) = room.sessions.remove(&id) {
                s.close.send_replace(Some(CLOSE_MEDIA_ENDED));
            }
        }
        // The person's live rights win over an older ticket's.
        let rights = room.rights.get(&t.user).copied().unwrap_or(t.rights);
        let refuse = {
            let known = room.people().contains(t.user.as_str());
            let (stage, audience) = room.counts();
            let full = if rights.audience {
                audience >= self.cfg.webinar_attendees as usize
            } else {
                stage >= self.cfg.max_people as usize
            };
            (!known && full)
                || room.sessions.values().filter(|s| s.user == t.user).count()
                    >= self.cfg.max_sessions_per_person as usize
        };
        if refuse {
            drop(room);
            st.tidy(&key);
            return Err(CLOSE_MEDIA_LIMIT);
        }
        let first = !room.has_session(&t.user);
        room.rights.insert(t.user.clone(), rights);
        if let Some(at) = room.departing.remove(&t.user) {
            st.deadlines
                .remove(&(at, key.0.clone(), key.1.clone(), t.user.clone()));
        }
        st.next_session += 1;
        let session = st.next_session;
        let (tx, packets) = mpsc::channel(self.cfg.queue);
        let (close, close_rx) = watch::channel(None);
        let _ = tx.try_send(filter::session_assigned(session));
        // The newcomer learns who is on the stage; the others learn of a
        // newcomer on the stage. Attendees are never announced (P 9.5.5).
        let present: Vec<String> = {
            let mut v: Vec<String> = room
                .sessions
                .values()
                .filter(|s| !s.audience)
                .map(|s| s.user.clone())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            v.sort();
            v
        };
        let count = (present.len() + usize::from(first && !rights.audience)) as i64;
        for u in present.iter().filter(|u| **u != t.user) {
            let _ = tx.try_send(filter::meeting(
                MeetingEventType::PARTICIPANT_JOINED,
                &t.room,
                u,
                count,
            ));
        }
        if first && !rights.audience {
            room.broadcast(
                None,
                &filter::meeting(
                    MeetingEventType::PARTICIPANT_JOINED,
                    &t.room,
                    &t.user,
                    count,
                ),
            );
        }
        room.sessions.insert(
            session,
            Sess {
                user: t.user.clone(),
                device: t.device.clone(),
                publish: rights.publish,
                screen: rights.screen,
                audience: rights.audience,
                tx,
                close,
                bucket: Bucket::new(self.cfg.max_bitrate_kbps, now),
                person,
                addr: addr_bucket,
                keyframes: [0; KEYFRAMES_PER_SECOND],
                drops: HashMap::new(),
            },
        );
        Ok(Attached {
            session,
            packets,
            close: close_rx,
        })
    }

    /// A session ended on its own (its socket went away). The person stays
    /// in the call for [`DEPARTURE_US`] unless they come back.
    pub fn detach(&self, org: &str, room: &str, session: u64) {
        let now = self.clock.now_us();
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let mut st = write(&self.state);
        let st = &mut *st;
        let Some(r) = st.rooms.get(&key).cloned() else {
            return;
        };
        {
            let mut r = lock(&r);
            let Some(gone) = r.sessions.remove(&session) else {
                return;
            };
            for s in r.sessions.values_mut() {
                s.drops.remove(&session);
            }
            if !r.has_session(&gone.user) {
                let at = now + DEPARTURE_US;
                r.departing.insert(gone.user.clone(), at);
                st.deadlines
                    .insert((at, org.to_owned(), room.to_owned(), gone.user.clone()));
                self.wake.notify_one();
            }
        }
        st.tidy(&key);
    }

    /// One packet from a session. `Some(code)` closes the session.
    ///
    /// The packet is parsed and re-encoded with no lock held: the room is
    /// locked once for what is known of the sender, and again for the limits
    /// and the fan-out. No lock of the relay is shared by two calls here.
    pub fn ingest(&self, org: &str, room: &str, session: u64, raw: &[u8]) -> Option<u16> {
        let now = self.clock.now_us();
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let r = read(&self.state).rooms.get(&key).cloned()?;
        let (user, publish, screen, audience, mut sframe, recheck) = {
            let g = lock(&r);
            let me = g.sessions.get(&session)?;
            let recheck = !g.sframe && now.saturating_sub(g.sframe_checked_us) >= SFRAME_RECHECK_US;
            (
                me.user.clone(),
                me.publish,
                me.screen,
                me.audience,
                g.sframe,
                recheck,
            )
        };
        if recheck {
            sframe = self.e2ee_on(org, room);
        }
        let verdict = filter::inspect(
            Sender {
                user: &user,
                session,
                publish,
                screen,
                max_packet: self.cfg.max_packet_bytes,
                sframe,
                guest: filter::is_guest(&user),
                audience,
            },
            raw,
        );
        let caps = self.caps_of(org);
        let mut guard = lock(&r);
        let r = &mut *guard;
        if recheck {
            r.sframe |= sframe;
            r.sframe_checked_us = now;
        }
        if !r.sessions.contains_key(&session) {
            return None;
        }
        let (bytes, kind, target) = match verdict {
            Verdict::Close(code) => return Some(code),
            Verdict::Drop(why) => {
                bump(&self.counters.dropped);
                if why == Dropped::Spoofed {
                    bump(&self.counters.spoofed);
                }
                if why == Dropped::NoRight {
                    bump(&self.counters.no_right);
                }
                return None;
            }
            Verdict::Reply(b) => {
                if let Some(s) = r.sessions.get(&session) {
                    let _ = s.tx.try_send(b);
                }
                return None;
            }
            Verdict::Forward {
                bytes,
                kind,
                target,
            } => (bytes, kind, target),
        };
        // Limits on what the sender sends.
        match kind {
            Kind::Video => {
                if !r.video.contains(&user) {
                    if r.video.len() >= self.cfg.max_video as usize {
                        bump(&self.counters.over_cap);
                        return None;
                    }
                    r.video.insert(user.clone());
                }
            }
            Kind::Screen => {
                if !r.screen.contains(&user) {
                    if r.screen.len() >= self.cfg.max_screen as usize {
                        bump(&self.counters.over_cap);
                        return None;
                    }
                    r.screen.insert(user.clone());
                }
            }
            Kind::Heartbeat { video, screen } => {
                if !video {
                    r.video.remove(&user);
                }
                if !screen {
                    r.screen.remove(&user);
                }
            }
            Kind::KeyframeRequest { screen } => {
                // Only to someone in the call; never to everyone.
                if !target
                    .as_deref()
                    .is_some_and(|t| t != user && r.has_session(t))
                {
                    bump(&self.counters.dropped);
                    return None;
                }
                let me = r.sessions.get_mut(&session)?;
                if me.keyframes[0] != 0 && now.saturating_sub(me.keyframes[0]) < SECOND_US {
                    bump(&self.counters.over_rate);
                    return None;
                }
                me.keyframes = [me.keyframes[1], now];
                if audience {
                    // The whole audience together, per sender and stream.
                    let key = (target.clone().unwrap_or_default(), screen);
                    let seen = r.audience_keyframes.entry(key).or_insert([0; 2]);
                    if seen[0] != 0 && now.saturating_sub(seen[0]) < SECOND_US {
                        bump(&self.counters.over_rate);
                        return None;
                    }
                    *seen = [seen[1], now];
                }
            }
            Kind::Control => {
                // Members on the stage only: a target is a member in the
                // call, never the sender, a guest or an attendee.
                if target.as_deref().is_some_and(|t| {
                    t == user || filter::is_guest(t) || !r.has_session(t) || r.is_audience(t)
                }) {
                    bump(&self.counters.dropped);
                    return None;
                }
                let bucket = r
                    .control
                    .entry(user.clone())
                    .or_insert_with(|| Packets::new(CONTROL_BURST, now));
                if !bucket.take(now, CONTROL_PER_SECOND, CONTROL_BURST) {
                    bump(&self.counters.over_rate);
                    return None;
                }
            }
            Kind::Audio => {}
        }
        // Bitrate: the session, the person, the address, then the call and
        // the organisation. Audio and heartbeats may overdraw down to a
        // floor; video and screens are dropped first.
        let soft = matches!(
            kind,
            Kind::Audio | Kind::Heartbeat { .. } | Kind::KeyframeRequest { .. } | Kind::Control
        );
        let n = raw.len();
        let max = self.cfg.max_bitrate_kbps;
        let sender_ok = {
            let me = r.sessions.get_mut(&session)?;
            me.bucket.take(n, now, max, soft)
                && lock(&me.person).take(n, now, max, soft)
                && me
                    .addr
                    .as_ref()
                    .is_none_or(|a| lock(a).take(n, now, self.address_kbps(), soft))
        };
        if !sender_ok {
            bump(&self.counters.over_rate);
            return None;
        }
        if let (Some(b), Some(k)) = (r.bucket.as_mut(), caps.call_kbps)
            && !b.take(n, now, k, soft)
        {
            bump(&self.counters.over_cap);
            if let Some(s) = r.sessions.get(&session) {
                let _ = s.tx.try_send(filter::congestion("", session));
            }
            return None;
        }
        if let (Some(b), Some(k)) = (r.org_bucket.as_ref(), caps.org_kbps)
            && !lock(b).take(n, now, k, soft)
        {
            bump(&self.counters.over_cap);
            return None;
        }
        // Fan out: the payload is shared, never copied per receiver.
        let mut congested: Vec<(String, u64)> = vec![];
        for (id, s) in r.sessions.iter_mut() {
            if *id == session
                || target.as_deref().is_some_and(|t| s.user != t)
                || (kind == Kind::Control && (filter::is_guest(&s.user) || s.audience))
            {
                continue;
            }
            match s.tx.try_send(bytes.clone()) {
                Ok(()) => bump(&self.counters.forwarded),
                Err(mpsc::error::TrySendError::Full(_)) => {
                    bump(&self.counters.queue_drops);
                    // A full attendee queue drops for that attendee only: a
                    // speaker never steps down for the audience (P 9.5.5).
                    if s.audience {
                        continue;
                    }
                    let d = s.drops.entry(session).or_default();
                    if now.saturating_sub(d.window_us) > SECOND_US {
                        d.window_us = now;
                        d.n = 0;
                    }
                    d.n += 1;
                    if d.n >= CONGESTION_DROPS && now.saturating_sub(d.notified_us) >= SECOND_US {
                        d.notified_us = now;
                        d.n = 0;
                        congested.push((s.user.clone(), session));
                    }
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
        for (receiver, sender) in congested {
            if let Some(s) = r.sessions.get(&sender) {
                let _ = s.tx.try_send(filter::congestion(&receiver, sender));
            }
        }
        None
    }

    // -------------------------------------------------- end of access

    /// The person's live sessions in a webinar (P 9.5.5) get `rights` at
    /// once. A role change goes through [`settle_rights`](Self::settle_rights),
    /// which keeps changes close together in order. Moving to the stage
    /// announces them to everyone; moving to the audience frees their camera
    /// and screen slots and tells everyone they left the stage. False when they have no session here.
    pub fn set_rights(&self, org: &str, room: &str, user: &str, rights: MediaRights) -> bool {
        self.change_rights(org, room, user, None, rights)
    }

    /// [`set_rights`](Self::set_rights), only while the person still has the
    /// rights `from`, when given.
    fn change_rights(
        &self,
        org: &str,
        room: &str,
        user: &str,
        from: Option<MediaRights>,
        rights: MediaRights,
    ) -> bool {
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let Some(r) = read(&self.state).rooms.get(&key).cloned() else {
            return false;
        };
        let mut r = lock(&r);
        if !r.people().contains(user) {
            return false;
        }
        if from.is_some_and(|f| r.rights.get(user) != Some(&f)) {
            return false;
        }
        let was = r.is_audience(user);
        r.rights.insert(user.to_owned(), rights);
        for s in r.sessions.values_mut().filter(|s| s.user == user) {
            s.publish = rights.publish;
            s.screen = rights.screen;
            s.audience = rights.audience;
        }
        if !rights.publish {
            r.video.remove(user);
        }
        if !rights.publish || !rights.screen {
            r.screen.remove(user);
        }
        if rights.audience {
            r.control.remove(user);
        }
        if was != rights.audience {
            let n = r.counts().0 as i64;
            let event = if rights.audience {
                MeetingEventType::PARTICIPANT_LEFT
            } else {
                MeetingEventType::PARTICIPANT_JOINED
            };
            // An attendee heard every stage arrival already.
            r.broadcast(None, &filter::meeting(event, room, user, n));
        }
        true
    }

    /// Cuts every session of `user` in `room` at once.
    pub fn cut(&self, org: &str, room: &str, user: &str) {
        write(&self.state).drop_user(&(org.to_owned(), room.to_owned()), user, CLOSE_MEDIA_ENDED);
    }

    /// Cuts every session of `user` in the organisation. The person is no
    /// longer in the calls: each is told through `media_left`.
    pub fn cut_user(&self, org: &str, user: &str) {
        let mut gone = vec![];
        {
            let mut st = write(&self.state);
            let keys: Vec<RoomKey> = st.rooms.keys().filter(|k| k.0 == org).cloned().collect();
            for k in keys {
                if st.drop_user(&k, user, protocol::CLOSE_TOKEN_REVOKED) {
                    gone.push(k.1);
                }
            }
        }
        if let Some(sink) = self.sink() {
            for room in gone {
                sink.media_left(org, &room, user);
            }
        }
    }

    /// Cuts every session of `user` in `room` because nobody could say
    /// whether they are still in the call. Unlike [`cut`](Self::cut) this is
    /// no removal: they may come back with a new ticket, and leave the call
    /// after the usual twenty seconds when they do not. `rights` is what they
    /// had before it was withheld, for when they come back.
    pub fn cut_for_now(&self, org: &str, room: &str, user: &str, rights: Option<MediaRights>) {
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let mut st = write(&self.state);
        if let (Some(rights), Some(r)) = (rights, st.rooms.get(&key))
            && let Some(held) = lock(r).rights.get_mut(user)
        {
            *held = rights;
        }
        self.drop_sessions(&mut st, &key, CLOSE_MEDIA_ENDED, |s| s.user == user);
    }

    /// Cuts the sessions opened with `device`. A person left with no other
    /// session leaves the call after the usual twenty seconds.
    pub fn cut_device(&self, org: &str, device: &str) {
        let mut st = write(&self.state);
        let keys: Vec<RoomKey> = st.rooms.keys().filter(|k| k.0 == org).cloned().collect();
        for key in keys {
            self.drop_sessions(&mut st, &key, protocol::CLOSE_TOKEN_REVOKED, |s| {
                s.device == device
            });
        }
    }

    /// Closes the sessions of one room that `which` picks and starts the
    /// departure of each person left with none.
    fn drop_sessions(
        &self,
        st: &mut State,
        key: &RoomKey,
        code: u16,
        which: impl Fn(&Sess) -> bool,
    ) {
        let now = self.clock.now_us();
        let Some(r) = st.rooms.get(key).cloned() else {
            return;
        };
        {
            let mut r = lock(&r);
            let ids: Vec<u64> = r
                .sessions
                .iter()
                .filter(|(_, s)| which(s))
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                let Some(s) = r.sessions.remove(&id) else {
                    continue;
                };
                s.close.send_replace(Some(code));
                for o in r.sessions.values_mut() {
                    o.drops.remove(&id);
                }
                if !r.has_session(&s.user) {
                    let at = now + DEPARTURE_US;
                    r.departing.insert(s.user.clone(), at);
                    st.deadlines
                        .insert((at, key.0.clone(), key.1.clone(), s.user.clone()));
                    self.wake.notify_one();
                }
            }
        }
        st.tidy(key);
    }

    /// Cuts every session of every organisation (the server is stopping).
    pub fn cut_all(&self) {
        let mut st = write(&self.state);
        for r in st.rooms.values() {
            for s in lock(r).sessions.values() {
                s.close.send_replace(Some(protocol::CLOSE_GOING_AWAY));
            }
        }
        st.rooms.clear();
        st.deadlines.clear();
    }

    /// Ends a room: its people are told, their sessions close.
    pub fn end_room(&self, org: &str, room: &str) {
        let mut st = write(&self.state);
        let key: RoomKey = (org.to_owned(), room.to_owned());
        let Some(r) = st.rooms.remove(&key) else {
            return;
        };
        let r = lock(&r);
        r.broadcast(
            None,
            &filter::meeting(MeetingEventType::MEETING_ENDED, room, "", 0),
        );
        for s in r.sessions.values() {
            s.close.send_replace(Some(CLOSE_MEDIA_ENDED));
        }
        for (u, at) in &r.departing {
            st.deadlines
                .remove(&(*at, org.to_owned(), room.to_owned(), u.clone()));
        }
    }

    pub fn room_members(&self, org: &str, room: &str) -> Vec<String> {
        let r = read(&self.state)
            .rooms
            .get(&(org.to_owned(), room.to_owned()))
            .cloned();
        let mut v: Vec<String> = r
            .map(|r| lock(&r).people().into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    // -------------------------------------------------- the one deadline

    /// How many departures wait for their deadline.
    pub fn pending_departures(&self) -> usize {
        read(&self.state).deadlines.len()
    }

    /// The earliest pending departure, microseconds.
    fn next_deadline(&self) -> Option<u64> {
        read(&self.state).deadlines.first().map(|d| d.0)
    }

    /// Ends the departures that are due; returns what to tell the server.
    fn fire_due(&self) -> Vec<Report> {
        let now = self.clock.now_us();
        let mut out = vec![];
        let mut st = write(&self.state);
        while let Some(first) = st.deadlines.first().cloned() {
            if first.0 > now {
                break;
            }
            st.deadlines.pop_first();
            let (_, org, room, user) = first;
            let key: RoomKey = (org.clone(), room.clone());
            let Some(r) = st.rooms.get(&key).cloned() else {
                continue;
            };
            let empty = {
                let mut r = lock(&r);
                if r.departing.remove(&user).is_none() {
                    continue;
                }
                r.video.remove(&user);
                r.screen.remove(&user);
                let audience = r.is_audience(&user);
                r.forget(&user);
                if !audience {
                    let n = r.counts().0 as i64;
                    r.broadcast(
                        None,
                        &filter::meeting(MeetingEventType::PARTICIPANT_LEFT, &room, &user, n),
                    );
                }
                r.sessions.is_empty() && r.departing.is_empty()
            };
            out.push(Report::Left(org.clone(), room.clone(), user));
            if empty {
                out.push(Report::Empty(org, room));
            }
            st.tidy(&key);
        }
        out
    }

    fn deliver(&self, reports: Vec<Report>) {
        let Some(sink) = self.sink() else {
            return;
        };
        for r in reports {
            match r {
                Report::Left(o, r, u) => sink.media_left(&o, &r, &u),
                Report::Empty(o, r) => sink.media_empty(&o, &r),
            }
        }
    }

    /// Runs the departure rule's deadline until the process ends. One armed
    /// sleep to the earliest departure; with none pending it only waits to
    /// be told of one.
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        self.started.call_once(move || {
            tokio::spawn(async move {
                loop {
                    match me.next_deadline() {
                        None => me.wake.notified().await,
                        Some(at) => {
                            let d = std::time::Duration::from_micros(
                                at.saturating_sub(me.clock.now_us()),
                            );
                            tokio::select! {
                                () = me.wake.notified() => {}
                                () = tokio::time::sleep(d) => {}
                            }
                        }
                    }
                    let due = me.fire_due();
                    me.deliver(due);
                }
            });
        });
    }
}

impl MediaServer for Relay {
    fn enabled(&self) -> bool {
        true
    }

    fn join<'a>(
        &'a self,
        _room: &'a str,
        _user: &'a str,
        _can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>> {
        // The relay answers through `join_media`.
        Box::pin(async { Err(MediaError::Unavailable) })
    }

    fn join_media<'a>(
        &'a self,
        req: MediaJoinRequest<'a>,
    ) -> BoxFuture<'a, Result<Option<MediaAccess>, MediaError>> {
        Box::pin(async move {
            let (ticket, expires_us) = self.issue(&req)?;
            let mut transports = vec![];
            let ws_base = req
                .base
                .replacen("https://", "wss://", 1)
                .replacen("http://", "ws://", 1);
            if let Some(url) = self.wt_url(&req) {
                // A ticket is single use: each transport gets its own.
                let (t2, _) = self.issue(&req)?;
                transports.push(MediaTransport {
                    kind: "webtransport".into(),
                    url,
                    ticket: t2,
                });
            }
            transports.push(MediaTransport {
                kind: "websocket".into(),
                url: format!("{ws_base}/v1/media/{}", req.room),
                ticket,
            });
            Ok(Some(MediaAccess {
                transports,
                limits: MediaLimits {
                    max_bitrate_kbps: self.cfg.max_bitrate_kbps,
                    video: self.cfg.max_video,
                    screen: self.cfg.max_screen,
                },
                expires_us,
            }))
        })
    }

    fn remove(&self, org: &str, room: &str, user: &str) {
        self.cut(org, room, user);
    }

    fn remove_user(&self, org: &str, user: &str) {
        self.cut_user(org, user);
    }

    fn remove_device(&self, org: &str, device: &str) {
        self.cut_device(org, device);
    }

    fn end(&self, org: &str, room: &str) {
        self.end_room(org, room);
    }

    fn members(&self, org: &str, room: &str) -> Vec<String> {
        self.room_members(org, room)
    }

    fn attach(&self, sink: Arc<dyn MediaSink>) {
        *write(&self.sink) = Some(sink);
    }

    fn wake(&self) {
        self.wake.notify_one();
    }
}

impl Relay {
    /// The WebTransport address for a participant, when it is on.
    fn wt_url(&self, req: &MediaJoinRequest<'_>) -> Option<String> {
        let base = self.webtransport_base(req.base)?;
        Some(format!("{base}/v1/media/{}", req.room))
    }

    /// Where WebTransport listens for clients of the public URL `base`
    /// (scheme, host and port), when it is on: the configured address, or
    /// the public host on the listener's port.
    pub fn webtransport_base(&self, base: &str) -> Option<String> {
        let wt = self.cfg.webtransport.as_ref()?;
        let port = self.wt_port()?;
        if !wt.url.is_empty() {
            return Some(wt.url.trim_end_matches('/').to_owned());
        }
        let host = url::Url::parse(base).ok()?.host_str()?.to_owned();
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        Some(format!("https://{host}:{port}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use server_store::ManualClock;

    impl Relay {
        /// Holds what a packet of `room` takes while it is handled.
        fn hold_room(&self, org: &str, room: &str) -> RoomRef {
            read(&self.state)
                .rooms
                .get(&(org.to_owned(), room.to_owned()))
                .cloned()
                .unwrap()
        }
    }

    fn open(r: &Relay, room: &str, user: &str) -> Attached {
        let req = MediaJoinRequest {
            org: "o",
            room,
            user,
            device: user,
            base: "http://127.0.0.1:1",
            rights: MediaRights {
                publish: true,
                screen: true,
                audience: false,
            },
        };
        let t = r.redeem(&r.issue(&req).unwrap().0).unwrap();
        r.open_session(&t).unwrap()
    }

    fn audio() -> Vec<u8> {
        use protobuf::Message as _;
        use videocall_types::protos::media_packet::MediaPacket;
        use videocall_types::protos::media_packet::media_packet::MediaType;
        use videocall_types::protos::packet_wrapper::PacketWrapper;
        use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;
        PacketWrapper {
            packet_type: PacketType::MEDIA.into(),
            data: MediaPacket {
                media_type: MediaType::AUDIO.into(),
                data: vec![1; 100],
                ..Default::default()
            }
            .write_to_bytes()
            .unwrap(),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap()
    }

    /// Finding 5: a packet of one call never waits on another call.
    #[test]
    fn a_busy_room_does_not_hold_up_another() {
        let r = Relay::new(
            RelayConfig::default(),
            Arc::new(ManualClock::new(1_000_000)),
        );
        let _a1 = open(&r, "call_a", "u_1");
        let b1 = open(&r, "call_b", "u_2");
        let mut b2 = open(&r, "call_b", "u_3");
        while b2.packets.try_recv().is_ok() {}
        let room_a = r.hold_room("o", "call_a");
        let held = lock(&room_a);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                r.ingest("o", "call_b", b1.session, &audio());
                let _ = tx.send(());
            });
            let done = rx.recv_timeout(std::time::Duration::from_secs(2));
            drop(held);
            assert!(done.is_ok(), "call_b's packet waited for call_a");
        });
        assert!(b2.packets.try_recv().is_ok());
    }

    // ------------------------------------------- control packets (P 9.5.4)

    fn control(target: &str) -> Vec<u8> {
        use protobuf::Message as _;
        use videocall_types::protos::media_packet::MediaPacket;
        use videocall_types::protos::packet_wrapper::PacketWrapper;
        use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;
        let mut sealed = vec![0b0000_0001u8];
        sealed.extend([0x5a; 24]);
        PacketWrapper {
            packet_type: PacketType::MEDIA.into(),
            data: MediaPacket {
                media_type: protobuf::EnumOrUnknown::from_i32(filter::CONTROL_MEDIA_TYPE),
                user_id: target.as_bytes().to_vec(),
                data: sealed,
                ..Default::default()
            }
            .write_to_bytes()
            .unwrap(),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap()
    }

    /// The control packets queued for a session: (wrapper sender, media sender).
    fn controls(a: &mut Attached) -> Vec<(String, String)> {
        use protobuf::Message as _;
        use videocall_types::protos::media_packet::MediaPacket;
        use videocall_types::protos::packet_wrapper::PacketWrapper;
        let mut out = vec![];
        while let Ok(b) = a.packets.try_recv() {
            let w = PacketWrapper::parse_from_bytes(&b).unwrap();
            let Ok(m) = MediaPacket::parse_from_bytes(&w.data) else {
                continue;
            };
            if m.media_type.value() == filter::CONTROL_MEDIA_TYPE {
                out.push((
                    String::from_utf8(w.user_id).unwrap(),
                    String::from_utf8(m.user_id).unwrap(),
                ));
            }
        }
        out
    }

    fn control_room() -> (Arc<Relay>, Arc<ManualClock>, [Attached; 5]) {
        let clock = Arc::new(ManualClock::new(1_000_000));
        let cfg = RelayConfig {
            queue: 1024,
            ..RelayConfig::default()
        };
        let r = Relay::new(cfg, clock.clone());
        let open_on = |user: &str, device: &str| {
            let req = MediaJoinRequest {
                org: "o",
                room: "c",
                user,
                device,
                base: "http://127.0.0.1:1",
                rights: MediaRights {
                    publish: true,
                    screen: true,
                    audience: false,
                },
            };
            let t = r.redeem(&r.issue(&req).unwrap().0).unwrap();
            r.open_session(&t).unwrap()
        };
        let mut s = [
            open_on("u_alice", "d_a"),
            open_on("u_bob", "d_b1"),
            open_on("u_bob", "d_b2"),
            open_on("u_carol", "d_c"),
            open_on("guest:cg_1", "guest:cg_1"),
        ];
        for a in &mut s {
            controls(a);
        }
        (r, clock, s)
    }

    #[test]
    fn control_without_a_target_reaches_every_member_and_no_guest() {
        let (r, _, mut s) = control_room();
        r.ingest("o", "c", s[0].session, &control(""));
        assert!(controls(&mut s[0]).is_empty(), "not back to the sender");
        for a in &mut s[1..4] {
            assert_eq!(
                controls(a),
                vec![("u_alice".to_owned(), "u_alice".to_owned())]
            );
        }
        assert!(controls(&mut s[4]).is_empty(), "never to a guest");
        // A guest's own control packet reaches nobody.
        r.ingest("o", "c", s[4].session, &control(""));
        for a in &mut s[..4] {
            assert!(controls(a).is_empty());
        }
    }

    #[test]
    fn control_with_a_target_reaches_that_persons_sessions_only() {
        let (r, _, mut s) = control_room();
        r.ingest("o", "c", s[0].session, &control("u_bob"));
        for a in &mut s[1..3] {
            assert_eq!(
                controls(a),
                vec![("u_alice".to_owned(), "u_alice".to_owned())],
                "bob's sessions are told it is from alice"
            );
        }
        for i in [0, 3, 4] {
            assert!(controls(&mut s[i]).is_empty(), "session {i}");
        }
        // A guest, oneself or someone not in the call is no target.
        for t in ["guest:cg_1", "u_alice", "u_nobody"] {
            r.ingest("o", "c", s[0].session, &control(t));
            for a in &mut s {
                assert!(controls(a).is_empty(), "{t}");
            }
        }
    }

    #[test]
    fn control_is_limited_to_sixty_a_second_with_a_burst_of_120() {
        let (r, clock, mut s) = control_room();
        for _ in 0..130 {
            r.ingest("o", "c", s[0].session, &control("u_carol"));
        }
        assert_eq!(controls(&mut s[3]).len(), 120, "the burst");
        assert!(r.stats().over_rate >= 10);
        clock.advance(500_000);
        for _ in 0..40 {
            r.ingest("o", "c", s[0].session, &control("u_carol"));
        }
        assert_eq!(controls(&mut s[3]).len(), 30, "half a second refills 30");
        // The bucket is the person's: bob's two sessions share one.
        for _ in 0..70 {
            r.ingest("o", "c", s[1].session, &control("u_carol"));
            r.ingest("o", "c", s[2].session, &control("u_carol"));
        }
        assert_eq!(controls(&mut s[3]).len(), 120);
    }

    // ------------------------------------------------ webinars (P 9.5.5)

    fn rights(audience: bool) -> MediaRights {
        MediaRights {
            publish: !audience,
            screen: !audience,
            audience,
        }
    }

    fn open_as(r: &Relay, user: &str, audience: bool) -> Result<Attached, u16> {
        let req = MediaJoinRequest {
            org: "o",
            room: "w",
            user,
            device: user,
            base: "http://127.0.0.1:1",
            rights: rights(audience),
        };
        let t = r.redeem(&r.issue(&req).unwrap().0).unwrap();
        r.open_session(&t)
    }

    fn keyframe_request(target: &str, stream: &[u8]) -> Vec<u8> {
        use videocall_types::protos::media_packet::media_packet::MediaType;
        wrap_media(videocall_types::protos::media_packet::MediaPacket {
            media_type: MediaType::KEYFRAME_REQUEST.into(),
            user_id: target.as_bytes().to_vec(),
            data: stream.to_vec(),
            ..Default::default()
        })
    }

    fn wrap_media(m: videocall_types::protos::media_packet::MediaPacket) -> Vec<u8> {
        use protobuf::Message as _;
        use videocall_types::protos::packet_wrapper::PacketWrapper;
        use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;
        PacketWrapper {
            packet_type: PacketType::MEDIA.into(),
            data: m.write_to_bytes().unwrap(),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap()
    }

    fn drain(a: &mut Attached) -> usize {
        let mut n = 0;
        while a.packets.try_recv().is_ok() {
            n += 1;
        }
        n
    }

    /// The MEETING packets queued for a session: (event, target user).
    fn meetings(a: &mut Attached) -> Vec<(MeetingEventType, String)> {
        use protobuf::Message as _;
        use videocall_types::protos::meeting_packet::MeetingPacket;
        use videocall_types::protos::packet_wrapper::PacketWrapper;
        use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;
        let mut out = vec![];
        while let Ok(b) = a.packets.try_recv() {
            let w = PacketWrapper::parse_from_bytes(&b).unwrap();
            if w.packet_type.enum_value() == Ok(PacketType::MEETING) {
                let m = MeetingPacket::parse_from_bytes(&w.data).unwrap();
                out.push((
                    m.event_type.enum_value().unwrap(),
                    String::from_utf8(m.target_user_id).unwrap(),
                ));
            }
        }
        out
    }

    #[test]
    fn attendees_are_never_announced_and_learn_the_stage() {
        let r = Relay::new(
            RelayConfig::default(),
            Arc::new(ManualClock::new(1_000_000)),
        );
        let mut host = open_as(&r, "u_host", false).unwrap();
        meetings(&mut host);
        let mut att = open_as(&r, "u_att", true).unwrap();
        assert!(
            meetings(&mut host).is_empty(),
            "no packet names an attendee"
        );
        assert_eq!(
            meetings(&mut att),
            vec![(MeetingEventType::PARTICIPANT_JOINED, "u_host".to_owned())]
        );
        // A promotion announces them; a demotion says they left the stage.
        assert!(r.set_rights("o", "w", "u_att", rights(false)));
        assert_eq!(
            meetings(&mut host),
            vec![(MeetingEventType::PARTICIPANT_JOINED, "u_att".to_owned())]
        );
        r.ingest("o", "w", att.session, &audio());
        assert_eq!(drain(&mut host), 1, "on stage, the audio goes");
        assert!(r.set_rights("o", "w", "u_att", rights(true)));
        assert_eq!(
            meetings(&mut host),
            vec![(MeetingEventType::PARTICIPANT_LEFT, "u_att".to_owned())]
        );
        r.ingest("o", "w", att.session, &audio());
        assert_eq!(drain(&mut host), 0, "back in the audience, nothing goes");
        assert!(r.stats().no_right >= 1);
        // An attendee leaving is not announced either.
        r.cut("o", "w", "u_att");
        assert!(meetings(&mut host).is_empty());
    }

    #[test]
    fn the_audience_and_the_stage_have_their_own_limits() {
        let cfg = RelayConfig {
            max_people: 1,
            webinar_attendees: 2,
            ..RelayConfig::default()
        };
        let r = Relay::new(cfg, Arc::new(ManualClock::new(1_000_000)));
        let _h = open_as(&r, "u_host", false).unwrap();
        assert_eq!(open_as(&r, "u_p", false).err(), Some(CLOSE_MEDIA_LIMIT));
        let _a1 = open_as(&r, "u_a1", true).unwrap();
        let _a2 = open_as(&r, "u_a2", true).unwrap();
        assert_eq!(open_as(&r, "u_a3", true).err(), Some(CLOSE_MEDIA_LIMIT));
        assert_eq!(
            RelayConfig {
                webinar_attendees: 5000,
                ..RelayConfig::default()
            }
            .clamped()
            .webinar_attendees,
            HARD_ATTENDEES
        );
    }

    #[test]
    fn the_audiences_keyframe_requests_are_coalesced_per_sender_and_stream() {
        let clock = Arc::new(ManualClock::new(1_000_000));
        let cfg = RelayConfig {
            queue: 1024,
            ..RelayConfig::default()
        };
        let r = Relay::new(cfg, clock.clone());
        let mut host = open_as(&r, "u_host", false).unwrap();
        let attendees: Vec<Attached> = (0..20)
            .map(|n| open_as(&r, &format!("u_a{n}"), true).unwrap())
            .collect();
        drain(&mut host);
        for a in &attendees {
            r.ingest("o", "w", a.session, &keyframe_request("u_host", b"VIDEO"));
        }
        assert_eq!(drain(&mut host), 2, "two a second from the whole audience");
        // Another stream has its own budget.
        for a in &attendees {
            r.ingest("o", "w", a.session, &keyframe_request("u_host", b"SCREEN"));
        }
        assert_eq!(drain(&mut host), 2);
        clock.advance(1_000_001);
        for a in &attendees {
            r.ingest("o", "w", a.session, &keyframe_request("u_host", b"VIDEO"));
        }
        assert_eq!(drain(&mut host), 2, "and two more the next second");
    }

    #[test]
    fn a_full_attendee_queue_never_tells_the_speaker() {
        let cfg = RelayConfig {
            queue: 2,
            ..RelayConfig::default()
        };
        let r = Relay::new(cfg, Arc::new(ManualClock::new(1_000_000)));
        let mut host = open_as(&r, "u_host", false).unwrap();
        let _att = open_as(&r, "u_att", true).unwrap();
        drain(&mut host);
        for _ in 0..20 {
            r.ingest("o", "w", host.session, &audio());
        }
        assert!(r.stats().queue_drops > 0);
        assert_eq!(drain(&mut host), 0, "no CONGESTION from the audience");
        // A stage receiver's full queue still says so.
        let _p = open_as(&r, "u_p", false).unwrap();
        drain(&mut host);
        for _ in 0..20 {
            r.ingest("o", "w", host.session, &audio());
        }
        assert!(drain(&mut host) > 0, "CONGESTION from the stage");
    }
}
