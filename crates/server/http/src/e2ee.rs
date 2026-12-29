//! Call key distribution (design D 6): the server side of MLS.
//!
//! The server is the delivery service of RFC 9750 and holds no MLS secret. It
//! keeps, in memory per call, the group id, the epoch, the last accepted
//! commits and the pending key packages, plus the roster of devices. It parses
//! exactly two tiny things by hand on the TLS presentation language of
//! RFC 9420 (D 6.5): the clear header of an MLS message (group id, epoch,
//! content type) and the credential and signature key of a KeyPackage. It
//! verifies no MLS signature and knows no key.
//!
//! Nothing here is stored and nothing runs on a timer: pending key packages
//! expire by the clock when the next operation reads them, and every map and
//! buffer is bounded ([`MAX_GROUPS`], [`COMMITS_KEPT`], [`MAX_KEY_PACKAGE`],
//! [`MAX_COMMIT`], [`MAX_WELCOME`], [`MAX_TOTAL_BYTES`]), with a share per
//! organisation ([`MAX_ORG_GROUPS`], [`MAX_ORG_BYTES`]) and per call
//! ([`MAX_GROUP_COMMIT_BYTES`]) so one tenant cannot fill the pools.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use protocol::{CALL_E2EE_SUITE, CallE2ee, CallE2eeCommitEntry, CallE2eeCommits, CallRosterEntry};

use crate::call_sync::Unread;
use crate::ratelimit::{LocalBucket, Tier};
use crate::store::{Clock, EventRow, Storage, sql as store_of};

pub use server_realtime::CallRosters;

impl server_media::E2eeGate for Groups {
    fn on(&self, org: &str, call: &str) -> bool {
        Groups::on(self, org, call)
    }
}

impl CallRosters for Groups {
    fn roster(&self, org: &str, call: &str) -> Vec<CallRosterEntry> {
        Groups::roster(self, org, call)
    }
}

/// A key package, decoded, at most (D 6.4).
pub const MAX_KEY_PACKAGE: usize = 4 * 1024;
/// A commit, decoded, at most.
pub const MAX_COMMIT: usize = 64 * 1024;
/// A welcome, decoded, at most.
pub const MAX_WELCOME: usize = 256 * 1024;
/// A welcome of a webinar, decoded, at most: the ratchet tree of a large
/// group (P 9.5.5).
pub const MAX_WEBINAR_WELCOME: usize = 1024 * 1024;
/// Commits kept per call.
pub const COMMITS_KEPT: usize = 16;
/// How long a member's pending key package waits for a commit.
pub const PENDING_US: u64 = 60_000_000;
/// How long a group must have accepted no commit, and the claimant's key
/// package must have waited, before a reset is allowed (P 9.5.3).
pub const RESET_AFTER_US: u64 = 10_000_000;
/// How long a waiting guest's key package is held: as long as the guest may
/// wait for a member's decision.
pub const GUEST_PENDING_US: u64 = crate::store::WAIT_US;
/// Commits a call accepts: a burst of ten, then ten a second (D 6.4).
const COMMIT_BURST: u32 = 10;
const COMMITS_PER_S: f64 = 10.0;
/// Calls with a group at once (a bound on memory).
pub const MAX_GROUPS: usize = 4096;
/// Devices and guests on one call's roster (the relay takes 100 people).
pub const MAX_ROSTER: usize = 1024;
/// Pending key packages in one call (one per device; the roster bounds it).
pub const MAX_PENDING: usize = 512;
/// Welcome recipients named in one commit.
pub const MAX_WELCOME_TO: usize = 300;
/// Bytes of commits and pending key packages held, all calls together.
pub const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
/// Calls with a group at once in one organisation.
pub const MAX_ORG_GROUPS: usize = 256;
/// Bytes of commits and pending key packages held in one organisation.
pub const MAX_ORG_BYTES: usize = 32 * 1024 * 1024;
/// Bytes of accepted commits one call keeps, besides [`COMMITS_KEPT`].
pub const MAX_GROUP_COMMIT_BYTES: usize = 256 * 1024;
/// A credential identity, bytes.
const MAX_IDENTITY: usize = 512;

const TAG_BYTES: usize = 16;

pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Decodes strict base64url (no padding).
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .ok()
}

/// Why a key distribution request was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A suite other than [`CALL_E2EE_SUITE`].
    UnknownSuite,
    /// No group has been created for the call.
    NoGroup,
    /// The device is not on the group's roster.
    NotMember,
    /// A group id that is not this call's (16 bytes, base64url).
    BadGroupId,
    /// The request did not parse as the MLS object it claims to be.
    BadMessage(&'static str),
    /// Someone else created or changed the group: the current epoch.
    Moved(u64),
    /// The commits asked for are older than the ones kept.
    TooOld,
    /// Over a size limit; the item named.
    TooLarge(&'static str),
    /// Too many groups or too many bytes held.
    Full,
    /// The call accepted its ten commits of this second.
    RateLimited,
    /// A webinar attendee's device: a passive member that never commits
    /// (P 9.5.5).
    Attendee,
    /// Who is on the stage could not be read: ask again.
    Unsettled,
}

/// One device or guest in a group.
#[derive(Clone, Debug, Default)]
struct Entry {
    /// The Ed25519 call identity key, base64url, when known.
    identity: Option<String>,
    guest: bool,
}

#[derive(Clone, Debug)]
struct Pending {
    bytes: Vec<u8>,
    identity: Option<String>,
    at: u64,
    /// When this device first began waiting: kept when it replaces its package.
    since: u64,
}

struct Group {
    suite: String,
    group_id: [u8; 16],
    epoch: u64,
    /// The device that created the group (never a guest).
    creator: (String, String),
    /// The device that posted the last accepted commit, if any: the one
    /// device that may have applied it without a key package of its own.
    head_author: Option<(String, String)>,
    /// When the group was created, reset or last accepted a commit.
    active_at: u64,
    /// Accepted commits, oldest first, at most [`COMMITS_KEPT`] and
    /// [`Limits::group_commit_bytes`].
    commits: VecDeque<(u64, Vec<u8>)>,
    /// `(user, device)`: a member's device or a guest as
    /// `(guest:<id>, guest:<id>)`.
    roster: BTreeMap<(String, String), Entry>,
    /// One pending key package per device or guest.
    pending: BTreeMap<(String, String), Pending>,
    /// Commits and pending key packages held for this group.
    bytes: usize,
    /// Accepted commits of this call: only a commit that won the epoch's
    /// compare-and-set spends it (D 6.4).
    rate: LocalBucket,
}

impl Group {
    fn new(
        suite: &str,
        group_id: [u8; 16],
        user: &str,
        device: &str,
        identity: Option<String>,
        now: u64,
    ) -> Self {
        let mut roster = BTreeMap::new();
        roster.insert(
            (user.to_owned(), device.to_owned()),
            Entry {
                identity,
                guest: false,
            },
        );
        Self {
            suite: suite.to_owned(),
            group_id,
            epoch: 0,
            creator: (user.to_owned(), device.to_owned()),
            head_author: None,
            active_at: now,
            commits: VecDeque::new(),
            roster,
            pending: BTreeMap::new(),
            bytes: 0,
            rate: LocalBucket::new(Tier::new(COMMIT_BURST, COMMITS_PER_S), now),
        }
    }

    fn e2ee(&self) -> CallE2ee {
        CallE2ee {
            suite: self.suite.clone(),
            group_id: b64(&self.group_id),
            epoch: self.epoch,
        }
    }

    fn member_recipients(&self, except: Option<(&str, &str)>) -> Vec<(String, String)> {
        self.roster
            .iter()
            .filter(|(_, e)| !e.guest)
            .filter(|((u, d), _)| Some((u.as_str(), d.as_str())) != except)
            .map(|((u, d), _)| (u.clone(), d.clone()))
            .collect()
    }

    fn guests(&self) -> Vec<String> {
        self.roster
            .keys()
            .filter(|(u, _)| u.starts_with("guest:"))
            .map(|(u, _)| u.trim_start_matches("guest:").to_owned())
            .collect()
    }

    /// Drops pending key packages whose time is up: sixty seconds for a
    /// member's, as long as a guest may wait for a waiting guest's. Returns
    /// the bytes freed.
    fn purge_pending(&mut self, now: u64) -> usize {
        let old: Vec<(String, String)> = self
            .pending
            .iter()
            .filter(|((u, _), p)| {
                let ttl = if u.starts_with("guest:") {
                    GUEST_PENDING_US
                } else {
                    PENDING_US
                };
                now.saturating_sub(p.at) >= ttl
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut freed = 0;
        for k in old {
            if let Some(p) = self.pending.remove(&k) {
                freed += p.bytes.len();
            }
        }
        self.bytes = self.bytes.saturating_sub(freed);
        freed
    }

    /// Takes one entry off the roster with its pending package; the bytes
    /// freed.
    fn drop_entry(&mut self, key: &(String, String)) -> usize {
        self.roster.remove(key);
        let freed = self.pending.remove(key).map_or(0, |p| p.bytes.len());
        self.bytes = self.bytes.saturating_sub(freed);
        freed
    }
}

#[derive(Default)]
struct State {
    groups: BTreeMap<(String, String), Group>,
    total_bytes: usize,
    /// Per organisation with a group: `(groups, bytes)`. An entry goes with
    /// the organisation's last group.
    orgs: HashMap<String, (usize, usize)>,
    /// What each live call is, as the last read of the store that worked
    /// says. An entry goes with its call.
    stages: HashMap<(String, String), Stage>,
    /// Calls whose last read failed: `stages` may be behind, or have nothing.
    stale: HashSet<(String, String)>,
    /// The reads of the store, numbered as they begin, and the calls with
    /// one under way.
    read: u64,
    reading: HashMap<(String, String), Reading>,
}

/// Who may commit in a call.
enum Stage {
    /// Everyone.
    Meeting,
    /// The stage of a webinar (user ids and `guest:<id>`).
    Webinar(BTreeSet<String>),
}

/// The reads of one call under way. A read that began before the newest one
/// that finished may be older than it, and is not used.
#[derive(Default)]
struct Reading {
    running: u32,
    newest: u64,
}

/// What one operation may hold: the totals before it, copied out of the
/// state so a group can be changed while they are consulted.
#[derive(Clone, Copy)]
struct Budget {
    total: usize,
    org: usize,
    limits: Limits,
}

impl Budget {
    /// Whether a group going from `old` to `new` bytes stays within both the
    /// organisation's share and the process's pool. Shrinking always fits.
    fn fits(&self, old: usize, new: usize) -> bool {
        new <= old
            || (self.total.saturating_sub(old) + new <= self.limits.total_bytes
                && self.org.saturating_sub(old) + new <= self.limits.org_bytes)
    }
}

impl State {
    fn stage(&self, org: &str, call: &str) -> Option<&BTreeSet<String>> {
        match self.stages.get(&(org.to_owned(), call.to_owned())) {
            Some(Stage::Webinar(stage)) => Some(stage),
            Some(Stage::Meeting) | None => None,
        }
    }

    /// Whether nobody can say who is on the stage: the last read failed. A
    /// call known to be a meeting stays one.
    fn doubt(&self, org: &str, call: &str) -> bool {
        let key = (org.to_owned(), call.to_owned());
        self.stale.contains(&key) && !matches!(self.stages.get(&key), Some(Stage::Meeting))
    }

    /// Whether `user` is off the stage of a webinar, as last read.
    fn off_stage(&self, org: &str, call: &str, user: &str) -> bool {
        self.stage(org, call).is_some_and(|s| !s.contains(user))
    }

    /// Whether `user` counts as a webinar attendee (never in a meeting):
    /// everyone does while there is doubt.
    fn attendee(&self, org: &str, call: &str, user: &str) -> bool {
        self.doubt(org, call) || self.off_stage(org, call, user)
    }

    fn webinar(&self, org: &str, call: &str) -> bool {
        self.stage(org, call).is_some()
    }

    /// The recipients of an attendee's key package: the stage's devices,
    /// who alone commit (P 9.5.5).
    fn stage_only(
        &self,
        org: &str,
        call: &str,
        devices: Vec<(String, String)>,
    ) -> Vec<(String, String)> {
        match self.stage(org, call) {
            Some(stage) => devices
                .into_iter()
                .filter(|(u, _)| stage.contains(u))
                .collect(),
            None => devices,
        }
    }

    /// A read of the call begins: its number.
    fn begin_read(&mut self, key: &(String, String)) -> u64 {
        self.read += 1;
        self.reading.entry(key.clone()).or_default().running += 1;
        self.read
    }

    /// Read `n` of the call finished. Whether it is the newest that did.
    fn end_read(&mut self, key: &(String, String), n: u64) -> bool {
        let Some(r) = self.reading.get_mut(key) else {
            return false;
        };
        let newest = n > r.newest;
        r.newest = r.newest.max(n);
        r.running = r.running.saturating_sub(1);
        if r.running == 0 {
            self.reading.remove(key);
        }
        newest
    }

    fn budget(&self, org: &str, limits: Limits) -> Budget {
        Budget {
            total: self.total_bytes,
            org: self.orgs.get(org).map_or(0, |o| o.1),
            limits,
        }
    }

    /// A group of `org` went from `old` to `new` bytes.
    fn settle(&mut self, org: &str, old: usize, new: usize) {
        self.total_bytes = (self.total_bytes + new).saturating_sub(old);
        if let Some(o) = self.orgs.get_mut(org) {
            o.1 = (o.1 + new).saturating_sub(old);
        }
    }

    fn room_for_group(&self, org: &str, limits: &Limits) -> bool {
        self.groups.len() < limits.groups
            && self.orgs.get(org).map_or(0, |o| o.0) < limits.org_groups
    }

    fn insert_group(&mut self, org: &str, call: &str, g: Group) {
        self.groups.insert((org.to_owned(), call.to_owned()), g);
        self.orgs.entry(org.to_owned()).or_default().0 += 1;
    }

    /// See [`Groups::prune`].
    fn prune(
        &mut self,
        org: &str,
        call: &str,
        active_users: &[String],
        admitted_guests: &[String],
    ) {
        let Some(g) = self.groups.get_mut(&(org.to_owned(), call.to_owned())) else {
            return;
        };
        let gone: Vec<(String, String)> = g
            .roster
            .iter()
            .filter(|((u, _), e)| {
                if e.guest {
                    let id = u.trim_start_matches("guest:");
                    !admitted_guests.iter().any(|a| a == id)
                } else {
                    !active_users.iter().any(|a| a == u)
                }
            })
            .map(|(k, _)| k.clone())
            .collect();
        let freed: usize = gone.iter().map(|k| g.drop_entry(k)).sum();
        self.settle(org, freed, 0);
    }

    fn remove_group(&mut self, key: &(String, String)) {
        self.stages.remove(key);
        self.stale.remove(key);
        // Reads under way are of the call before it ended.
        if let Some(r) = self.reading.get_mut(key) {
            r.newest = self.read;
        }
        let Some(g) = self.groups.remove(key) else {
            return;
        };
        self.settle(&key.0, g.bytes, 0);
        if let Some(o) = self.orgs.get_mut(&key.0) {
            o.0 = o.0.saturating_sub(1);
            if o.0 == 0 {
                self.orgs.remove(&key.0);
            }
        }
    }
}

/// The in-memory pools of key distribution (S 8.6.9, P 9.5.3): global
/// caps, and per-organisation shares so one tenant cannot fill them.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Calls with a group at once, all organisations.
    pub groups: usize,
    /// Calls with a group at once in one organisation.
    pub org_groups: usize,
    /// Bytes of commits and pending key packages held, all organisations.
    pub total_bytes: usize,
    /// The same in one organisation.
    pub org_bytes: usize,
    /// Bytes of accepted commits one call keeps (older ones go first).
    pub group_commit_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            groups: MAX_GROUPS,
            org_groups: MAX_ORG_GROUPS,
            total_bytes: MAX_TOTAL_BYTES,
            org_bytes: MAX_ORG_BYTES,
            group_commit_bytes: MAX_GROUP_COMMIT_BYTES,
        }
    }
}

/// The groups of every call: the in-memory delivery service.
pub struct Groups {
    clock: Arc<dyn Clock>,
    limits: Limits,
    state: Mutex<State>,
}

/// What a commit asks the delivery side to fan out. `epoch` is the epoch the
/// commit was made in, which is the epoch its frame carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub epoch: u64,
    pub commit: Vec<u8>,
    pub devices: Vec<(String, String)>,
    pub guests: Vec<String>,
    pub welcome: Option<Vec<u8>>,
    pub welcome_devices: Vec<(String, String)>,
    pub welcome_guests: Vec<String>,
}

/// A commit a member posts (D 6.2).
pub struct CommitRequest<'a> {
    /// The epoch the commit was made in.
    pub epoch: u64,
    /// The serialised MLS message.
    pub bytes: Vec<u8>,
    /// The Welcome for `welcome_to`, if any.
    pub welcome: Option<Vec<u8>>,
    /// Devices (`de_...`) or guests (`guest:<id>`) the Welcome is for.
    pub welcome_to: &'a [String],
}

/// A member's pending key package kept across a group reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetKeyPackage {
    pub user: String,
    pub device: String,
    pub bytes: Vec<u8>,
    pub identity: Option<String>,
}

/// What a group reset asks the delivery side to fan out (P 9.5.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reset {
    /// The member devices except the claimant.
    pub devices: Vec<(String, String)>,
    /// The members' pending key packages, kept for the claimant.
    pub key_packages: Vec<ResetKeyPackage>,
    /// The admitted guests, who get a fresh `admitted` frame.
    pub guests: Vec<String>,
}

/// The outcome of `POST /calls/{id}/e2ee/group`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub epoch: u64,
    /// Set when the claim replaced an orphaned group.
    pub reset: Option<Reset>,
}

/// What a guest's admission asks the delivery side to fan out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub key_package: Option<Vec<u8>>,
    pub identity: Option<String>,
    pub devices: Vec<(String, String)>,
}

/// What a guest's key package asks the delivery side to fan out, once the
/// guest has been admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestPackage {
    pub key_package: Vec<u8>,
    pub identity: Option<String>,
    pub devices: Vec<(String, String)>,
}

/// Who is in a call, as one read of the store finds it.
#[derive(Clone, Debug, Default)]
struct Seen {
    people: Vec<String>,
    guests: Vec<String>,
    /// The stage of a webinar, `None` for a meeting.
    stage: Option<Vec<String>>,
    /// The call is over, or gone with its conversation.
    ended: bool,
}

fn read_call(s: &dyn Storage, call: &str) -> crate::store::Result<Seen> {
    let s = store_of(s);
    if !s.call_is_live(call)? {
        return Ok(Seen {
            ended: true,
            ..Seen::default()
        });
    }
    Ok(Seen {
        people: s.call_participants(call)?,
        guests: s.call_guest_ids(call)?,
        stage: s.call_stage(call)?,
        ended: false,
    })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Groups {
    pub fn new(clock: Arc<dyn Clock>) -> Arc<Self> {
        Self::with_limits(clock, Limits::default())
    }

    /// [`Groups::new`] with other pool sizes (tests use small ones).
    pub fn with_limits(clock: Arc<dyn Clock>, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            clock,
            limits,
            state: Mutex::default(),
        })
    }

    fn now(&self) -> u64 {
        self.clock.now_us()
    }

    /// Bytes held, all organisations (for tests).
    #[cfg(test)]
    fn held(&self) -> usize {
        lock(&self.state).total_bytes
    }

    /// Joins the call's group, creating it with this device alone when the
    /// call has none. Returns the group object and whether this device was
    /// new to the roster.
    pub fn join(
        &self,
        org: &str,
        call: &str,
        suite: &str,
        user: &str,
        device: &str,
        identity: Option<String>,
    ) -> Result<(CallE2ee, bool), Error> {
        if suite != CALL_E2EE_SUITE {
            return Err(Error::UnknownSuite);
        }
        let now = self.now();
        let mut st = lock(&self.state);
        let key = (org.to_owned(), call.to_owned());
        if let Some(g) = st.groups.get_mut(&key) {
            let added = match g.roster.get_mut(&(user.to_owned(), device.to_owned())) {
                Some(e) => {
                    if e.identity.is_none() {
                        e.identity = identity;
                    }
                    false
                }
                None => {
                    if g.roster.len() >= MAX_ROSTER {
                        return Err(Error::Full);
                    }
                    g.roster.insert(
                        (user.to_owned(), device.to_owned()),
                        Entry {
                            identity,
                            guest: false,
                        },
                    );
                    true
                }
            };
            return Ok((g.e2ee(), added));
        }
        if !st.room_for_group(org, &self.limits) {
            return Err(Error::Full);
        }
        let mut group_id = [0u8; 16];
        getrandom::fill(&mut group_id).map_err(|_| Error::Full)?;
        let g = Group::new(suite, group_id, user, device, identity, now);
        let out = g.e2ee();
        st.insert_group(org, call, g);
        Ok((out, true))
    }

    /// `POST /calls/{id}/e2ee/group`: this device creates the group with the
    /// id it was given, or loses the race. Idempotent for the creator. With
    /// `replaces` it claims a fresh id for a group nobody can apply the
    /// commits of (P 9.5.3): allowed only when the group is orphaned, that is
    /// the claimant and every other member device except the author of the
    /// last commit wait with a live key package.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        org: &str,
        call: &str,
        group_id: &str,
        replaces: Option<&str>,
        user: &str,
        device: &str,
        identity: Option<String>,
    ) -> Result<Created, Error> {
        let raw = unb64(group_id).ok_or(Error::BadGroupId)?;
        let id: [u8; 16] = raw.try_into().map_err(|_| Error::BadGroupId)?;
        let old_id = match replaces {
            Some(r) => {
                let raw = unb64(r).ok_or(Error::BadGroupId)?;
                Some(<[u8; 16]>::try_from(raw).map_err(|_| Error::BadGroupId)?)
            }
            None => None,
        };
        let now = self.now();
        let mut st = lock(&self.state);
        let key = (org.to_owned(), call.to_owned());
        let me = (user.to_owned(), device.to_owned());
        if old_id.is_some() && st.groups.contains_key(&key) {
            // Expired packages (a guest's too) must not count or survive.
            self.purge(&mut st, org, call, now)?;
        }
        let Some(g) = st.groups.get(&key) else {
            if old_id.is_some() {
                return Err(Error::NoGroup);
            }
            if !st.room_for_group(org, &self.limits) {
                return Err(Error::Full);
            }
            st.insert_group(
                org,
                call,
                Group::new(CALL_E2EE_SUITE, id, user, device, identity, now),
            );
            return Ok(Created {
                epoch: 0,
                reset: None,
            });
        };
        if g.group_id == id && g.creator == me {
            return Ok(Created {
                epoch: g.epoch,
                reset: None,
            });
        }
        let Some(old_id) = old_id else {
            return Err(Error::Moved(g.epoch));
        };
        if g.group_id != old_id || g.group_id == id {
            return Err(Error::Moved(g.epoch));
        }
        if st.doubt(org, call) {
            return Err(Error::Unsettled);
        }
        // Orphaned: every member device but the last committer, and the
        // claimant, waits with a key package that has not expired.
        let live = |k: &(String, String)| {
            g.pending
                .get(k)
                .is_some_and(|p| now.saturating_sub(p.at) < PENDING_US)
        };
        // The server enforces the wait: the group took no commit for
        // RESET_AFTER_US and the claimant has waited as long.
        let waited = now.saturating_sub(g.active_at) >= RESET_AFTER_US
            && g.pending
                .get(&me)
                .is_some_and(|p| now.saturating_sub(p.since) >= RESET_AFTER_US);
        let claimant_ok = waited && g.roster.get(&me).is_some_and(|e| !e.guest) && live(&me);
        let others_ok = g
            .roster
            .iter()
            .filter(|(_, e)| !e.guest)
            .filter(|(k, _)| **k != me && Some(*k) != g.head_author.as_ref())
            .filter(|((u, _), _)| !st.attendee(org, call, u))
            .all(|(k, _)| live(k));
        if !claimant_ok || !others_ok || st.attendee(org, call, user) {
            return Err(Error::Moved(g.epoch));
        }
        let g = st.groups.get_mut(&key).ok_or(Error::NoGroup)?;
        let old_bytes = g.bytes;
        // The claimant's own package is spent (it is the creator now); an
        // admitted guest's stale one is dropped (it sends a fresh one after
        // its new `admitted`); a waiting guest's package is not tied to a
        // group and stays.
        let admitted: BTreeSet<(String, String)> = g
            .roster
            .iter()
            .filter(|(_, e)| e.guest)
            .map(|(k, _)| k.clone())
            .collect();
        g.pending.remove(&me);
        g.pending.retain(|k, _| !admitted.contains(k));
        g.pending
            .retain(|(u, _), p| u.starts_with("guest:") || now.saturating_sub(p.at) < PENDING_US);
        g.group_id = id;
        g.epoch = 0;
        g.creator = me.clone();
        g.head_author = None;
        g.active_at = now;
        g.commits.clear();
        g.bytes = g.pending.values().map(|p| p.bytes.len()).sum();
        let new_bytes = g.bytes;
        let reset = Reset {
            devices: g.member_recipients(Some((user, device))),
            key_packages: g
                .pending
                .iter()
                .filter(|((u, _), _)| !u.starts_with("guest:"))
                .map(|((u, d), p)| ResetKeyPackage {
                    user: u.clone(),
                    device: d.clone(),
                    bytes: p.bytes.clone(),
                    identity: p.identity.clone(),
                })
                .collect(),
            guests: g.guests(),
        };
        st.settle(org, old_bytes, new_bytes);
        Ok(Created {
            epoch: 0,
            reset: Some(reset),
        })
    }

    /// The call's group, for a join answer, an admitted frame or a gate.
    pub fn group(&self, org: &str, call: &str) -> Option<CallE2ee> {
        lock(&self.state)
            .groups
            .get(&(org.to_owned(), call.to_owned()))
            .map(Group::e2ee)
    }

    /// Whether the call has end-to-end encryption on (D 9).
    pub fn on(&self, org: &str, call: &str) -> bool {
        lock(&self.state)
            .groups
            .contains_key(&(org.to_owned(), call.to_owned()))
    }

    /// The roster as the `Call` object carries it: member devices first, then
    /// guests, each sorted.
    pub fn roster(&self, org: &str, call: &str) -> Vec<CallRosterEntry> {
        let st = lock(&self.state);
        let Some(g) = st.groups.get(&(org.to_owned(), call.to_owned())) else {
            return vec![];
        };
        // A webinar's roster on the Call shows the stage only; the group
        // holds the audience's devices too (P 9.5.5).
        let mut out: Vec<CallRosterEntry> = g
            .roster
            .iter()
            .filter(|((user, _), _)| !st.off_stage(org, call, user))
            .map(|((user, device), e)| CallRosterEntry {
                user: user.clone(),
                device: device.clone(),
                identity_key: e.identity.clone(),
            })
            .collect();
        out.sort_by_key(|e| {
            (
                e.device.starts_with("guest:"),
                e.user.clone(),
                e.device.clone(),
            )
        });
        out
    }

    /// A member device's roster entry: `(is a member, its identity key)`.
    pub fn member(&self, org: &str, call: &str, user: &str, device: &str) -> bool {
        lock(&self.state)
            .groups
            .get(&(org.to_owned(), call.to_owned()))
            .is_some_and(|g| {
                g.roster
                    .get(&(user.to_owned(), device.to_owned()))
                    .is_some_and(|e| !e.guest)
            })
    }

    /// A guest's roster entry.
    pub fn guest(&self, org: &str, call: &str, guest: &str) -> bool {
        lock(&self.state)
            .groups
            .get(&(org.to_owned(), call.to_owned()))
            .is_some_and(|g| {
                g.roster
                    .get(&(format!("guest:{guest}"), format!("guest:{guest}")))
                    .is_some_and(|e| e.guest)
            })
    }

    /// Records a device's identity key after it registered one.
    pub fn set_identity(&self, org: &str, device: &str, key: &str) {
        let mut st = lock(&self.state);
        for ((o, _), g) in st.groups.iter_mut() {
            if o != org {
                continue;
            }
            for ((_, d), e) in g.roster.iter_mut() {
                if d == device {
                    e.identity = Some(key.to_owned());
                }
            }
        }
    }

    /// Expires the group's old pending packages and releases their bytes;
    /// then the budget for what comes next.
    fn purge(&self, st: &mut State, org: &str, call: &str, now: u64) -> Result<Budget, Error> {
        let g = st
            .groups
            .get_mut(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        let old = g.bytes;
        g.purge_pending(now);
        let new = g.bytes;
        st.settle(org, old, new);
        Ok(st.budget(org, self.limits))
    }

    /// Accepts a member key package: at most [`MAX_KEY_PACKAGE`], one pending
    /// per device, replaced by a new one; returns the member devices it goes
    /// to. The roster learns the device's identity key from the package's
    /// signature key when it has none yet (the route checked that key is the
    /// device's registered one).
    pub fn key_package(
        &self,
        org: &str,
        call: &str,
        user: &str,
        device: &str,
        bytes: Vec<u8>,
    ) -> Result<Vec<(String, String)>, Error> {
        if bytes.len() > MAX_KEY_PACKAGE {
            return Err(Error::TooLarge("key_package"));
        }
        let parsed = parse_key_package(&bytes).ok_or(Error::BadMessage("key_package"))?;
        let identity = b64(&parsed.signature_key);
        let now = self.now();
        let mut st = lock(&self.state);
        let budget = self.purge(&mut st, org, call, now)?;
        // Who gets the package depends on who is on the stage.
        if st.doubt(org, call) {
            return Err(Error::Unsettled);
        }
        let g = st
            .groups
            .get_mut(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        let key = (user.to_owned(), device.to_owned());
        match g.roster.get_mut(&key) {
            Some(e) if !e.guest => {
                if e.identity.is_none() {
                    e.identity = Some(identity.clone());
                }
            }
            _ => return Err(Error::NotMember),
        }
        if g.pending.len() >= MAX_PENDING && !g.pending.contains_key(&key) {
            return Err(Error::Full);
        }
        let old = g.bytes;
        let before = g.pending.get(&key).map_or(0, |p| p.bytes.len());
        let since = g.pending.get(&key).map_or(now, |p| p.since);
        let mut new = old - before + bytes.len();
        let mut evict = None;
        if !budget.fits(old, new) {
            // Drop the oldest other pending package of this call, but only
            // when that makes room: a refused package never changes the group.
            let oldest = g
                .pending
                .iter()
                .filter(|(k, _)| **k != key)
                .min_by_key(|(_, p)| p.at)
                .map(|(k, p)| (k.clone(), p.bytes.len()));
            match oldest {
                Some((k, n)) if budget.fits(old, new - n) => {
                    new -= n;
                    evict = Some(k);
                }
                _ => return Err(Error::Full),
            }
        }
        if let Some(k) = evict {
            g.pending.remove(&k);
        }
        g.pending.insert(
            key,
            Pending {
                bytes,
                identity: Some(identity),
                at: now,
                since,
            },
        );
        g.bytes = new;
        let recipients = g.member_recipients(Some((user, device)));
        st.settle(org, old, new);
        if st.attendee(org, call, user) {
            return Ok(st.stage_only(org, call, recipients));
        }
        Ok(recipients)
    }

    /// A guest's key package, which passes to the members only once a member
    /// admitted the guest (D 6.3). A waiting guest's package is held as long
    /// as the guest may wait ([`GUEST_PENDING_US`]).
    pub fn guest_key_package(
        &self,
        org: &str,
        call: &str,
        guest: &str,
        bytes: Vec<u8>,
        identity: String,
        admitted: bool,
    ) -> Result<Option<GuestPackage>, Error> {
        if bytes.len() > MAX_KEY_PACKAGE {
            return Err(Error::TooLarge("key_package"));
        }
        let now = self.now();
        let mut st = lock(&self.state);
        let budget = self.purge(&mut st, org, call, now)?;
        let g = st
            .groups
            .get_mut(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        let key = (format!("guest:{guest}"), format!("guest:{guest}"));
        if !admitted {
            // Waiting guests keep one pending package; it never reaches a
            // member until admission.
            if g.pending.len() >= MAX_PENDING && !g.pending.contains_key(&key) {
                return Err(Error::Full);
            }
            let old = g.bytes;
            let before = g.pending.get(&key).map_or(0, |p| p.bytes.len());
            let new = old - before + bytes.len();
            if !budget.fits(old, new) {
                return Err(Error::Full);
            }
            g.pending.insert(
                key,
                Pending {
                    bytes,
                    identity: Some(identity),
                    at: now,
                    since: now,
                },
            );
            g.bytes = new;
            st.settle(org, old, new);
            return Ok(None);
        }
        match g.roster.get_mut(&key) {
            Some(e) => e.identity = Some(identity.clone()),
            None => {
                if g.roster.len() >= MAX_ROSTER {
                    return Err(Error::Full);
                }
                g.roster.insert(
                    key,
                    Entry {
                        identity: Some(identity.clone()),
                        guest: true,
                    },
                );
            }
        }
        let devices = g.member_recipients(None);
        let who = format!("guest:{guest}");
        let devices = if st.attendee(org, call, &who) {
            st.stage_only(org, call, devices)
        } else {
            devices
        };
        Ok(Some(GuestPackage {
            key_package: bytes,
            identity: Some(identity),
            devices,
        }))
    }

    /// A member admitted a guest: its pending key package (if any) goes to
    /// the members, and the guest joins the roster.
    pub fn admit_guest(&self, org: &str, call: &str, guest: &str) -> Option<Admission> {
        let now = self.now();
        let mut st = lock(&self.state);
        self.purge(&mut st, org, call, now).ok()?;
        let g = st.groups.get_mut(&(org.to_owned(), call.to_owned()))?;
        let key = (format!("guest:{guest}"), format!("guest:{guest}"));
        if !g.roster.contains_key(&key) && g.roster.len() >= MAX_ROSTER {
            return None;
        }
        let old = g.bytes;
        let pending = g.pending.remove(&key);
        g.bytes = old - pending.as_ref().map_or(0, |p| p.bytes.len());
        let new = g.bytes;
        let identity = pending.as_ref().and_then(|p| p.identity.clone());
        let entry = g.roster.entry(key).or_insert(Entry {
            identity: None,
            guest: true,
        });
        if entry.identity.is_none() {
            entry.identity = identity.clone();
        }
        let devices = g.member_recipients(None);
        st.settle(org, old, new);
        let who = format!("guest:{guest}");
        let devices = if st.attendee(org, call, &who) {
            st.stage_only(org, call, devices)
        } else {
            devices
        };
        Some(Admission {
            key_package: pending.map(|p| p.bytes),
            identity,
            devices,
        })
    }

    /// A guest left, was removed or was denied: off the roster and its
    /// pending package goes.
    pub fn remove_guest(&self, org: &str, call: &str, guest: &str) {
        let mut st = lock(&self.state);
        let Some(g) = st.groups.get_mut(&(org.to_owned(), call.to_owned())) else {
            return;
        };
        let freed = g.drop_entry(&(format!("guest:{guest}"), format!("guest:{guest}")));
        st.settle(org, freed, 0);
    }

    /// Removes a member's devices whose person is no longer in the call, and
    /// guests that are no longer admitted.
    pub fn prune(
        &self,
        org: &str,
        call: &str,
        active_users: &[String],
        admitted_guests: &[String],
    ) {
        lock(&self.state).prune(org, call, active_users, admitted_guests);
    }

    /// A device's access ended (signed out, revoked) while its person may
    /// stay in calls: it leaves every group of the organisation. Returns the
    /// calls whose roster changed, which the caller announces again.
    pub fn remove_device(&self, org: &str, device: &str) -> Vec<String> {
        let mut st = lock(&self.state);
        let mut calls = vec![];
        let mut freed = 0;
        for ((o, call), g) in st.groups.iter_mut() {
            if o != org {
                continue;
            }
            let gone: Vec<(String, String)> = g
                .roster
                .iter()
                .filter(|((_, d), e)| !e.guest && d == device)
                .map(|(k, _)| k.clone())
                .collect();
            if gone.is_empty() {
                continue;
            }
            freed += gone.iter().map(|k| g.drop_entry(k)).sum::<usize>();
            calls.push(call.clone());
        }
        st.settle(org, freed, 0);
        calls
    }

    /// The call ended: the group goes, with everything it held.
    pub fn end(&self, org: &str, call: &str) {
        lock(&self.state).remove_group(&(org.to_owned(), call.to_owned()));
    }

    /// Whether `user` is an attendee of the webinar (false in a meeting).
    /// True for everyone while nobody can say who is on the stage.
    pub fn is_attendee(&self, org: &str, call: &str, user: &str) -> bool {
        lock(&self.state).attendee(org, call, user)
    }

    /// Whether the store was read for this call and the last read worked.
    /// When it was not, [`sync_call`](Self::sync_call) comes first.
    pub(crate) fn settled(&self, org: &str, call: &str) -> bool {
        let key = (org.to_owned(), call.to_owned());
        let st = lock(&self.state);
        st.stages.contains_key(&key) && !st.stale.contains(&key)
    }

    /// Drops the groups of calls `live` says are gone (a conversation or
    /// workspace deleted without a `call_ended`). `live` may read the store:
    /// it is asked with nothing locked.
    pub fn retain_live(&self, org: &str, live: impl Fn(&str) -> bool) {
        let calls: BTreeSet<(String, String)> = {
            let st = lock(&self.state);
            let known = st.groups.keys().chain(st.stages.keys()).chain(&st.stale);
            known.filter(|(o, _)| o == org).cloned().collect()
        };
        for key in calls {
            if !live(&key.1) {
                lock(&self.state).remove_group(&key);
            }
        }
    }

    /// Brings the group of `call` to what `read` finds in the store, which is
    /// read with nothing locked. Of reads that overlap the one that began
    /// last counts, whatever order they finish in. A read that fails takes
    /// nobody off, and leaves the stage in doubt until one works. False when
    /// this read is the one to do again.
    fn follow(
        &self,
        org: &str,
        call: &str,
        read: impl FnOnce() -> crate::store::Result<Seen>,
    ) -> bool {
        let key = (org.to_owned(), call.to_owned());
        let n = lock(&self.state).begin_read(&key);
        let seen = read();
        let mut st = lock(&self.state);
        let newest = st.end_read(&key, n);
        match seen {
            // A call that ended does not come back.
            Ok(seen) if seen.ended => st.remove_group(&key),
            _ if !newest => {}
            Ok(seen) => {
                st.prune(org, call, &seen.people, &seen.guests);
                st.stale.remove(&key);
                let stage = match seen.stage {
                    Some(on) => Stage::Webinar(on.into_iter().collect()),
                    None => Stage::Meeting,
                };
                st.stages.insert(key, stage);
            }
            Err(_) => {
                st.stale.insert(key);
                return false;
            }
        }
        true
    }

    /// Reads who is in one call and on its stage. False when that failed.
    pub(crate) fn sync_call(&self, org: &str, s: &dyn Storage, call: &str) -> bool {
        self.follow(org, call, || read_call(s, call))
    }

    /// Drops the groups of calls that are gone. False when a read failed: the
    /// group of that call stays.
    pub(crate) fn sync_live(&self, org: &str, s: &dyn Storage) -> bool {
        let failed = std::cell::Cell::new(false);
        self.retain_live(org, |call| {
            store_of(s).call_is_live(call).unwrap_or_else(|_| {
                failed.set(true);
                true
            })
        });
        !failed.get()
    }

    /// Follows a committed batch of events: a call's roster is the people in
    /// it, a guest that left comes off, a call that ended takes its group.
    /// Answers what it could not read.
    pub(crate) fn sync(&self, org: &str, s: &dyn Storage, rows: &[EventRow]) -> Unread {
        let mut unread = Unread::default();
        for row in rows {
            let call = row.payload["call"].as_str().unwrap_or_default();
            match row.kind.as_str() {
                "call_ended" => self.end(org, call),
                "call_started" | "call_updated" => {
                    if !self.sync_call(org, s, call) {
                        unread.calls.insert(call.to_owned());
                    }
                }
                "call_guest_left" => {
                    let guest = row.payload["guest"].as_str().unwrap_or_default();
                    self.remove_guest(org, call, guest);
                }
                "conversation_deleted" => unread.live |= !self.sync_live(org, s),
                _ => {}
            }
        }
        unread
    }

    /// Webinars whose audience changed without a `call_updated` (P 9.5.5):
    /// the devices of attendees who left come off their groups. Answers what
    /// it could not read.
    pub(crate) fn sync_audience(&self, org: &str, s: &dyn Storage, calls: &[String]) -> Unread {
        let mut unread = Unread::default();
        for call in calls {
            let key = (org.to_owned(), call.clone());
            let follows = {
                let st = lock(&self.state);
                // A read under way began before this change: a newer one
                // keeps it from taking off a device that joins now.
                st.groups.contains_key(&key) || st.reading.contains_key(&key)
            };
            if follows && !self.sync_call(org, s, call) {
                unread.calls.insert(call.clone());
            }
        }
        unread
    }

    /// Accepts a commit, a compare-and-set on the epoch (D 5.4). The header
    /// must name this group, this epoch and a commit. Only a commit that wins
    /// the compare-and-set spends the call's commit rate.
    pub fn commit(
        &self,
        org: &str,
        call: &str,
        user: &str,
        device: &str,
        req: CommitRequest<'_>,
    ) -> Result<Accepted, Error> {
        let CommitRequest {
            epoch,
            bytes,
            welcome,
            welcome_to,
        } = req;
        if bytes.len() > MAX_COMMIT {
            return Err(Error::TooLarge("commit"));
        }
        let welcome_cap = {
            let st = lock(&self.state);
            if st.doubt(org, call) {
                return Err(Error::Unsettled);
            }
            if st.webinar(org, call) {
                MAX_WEBINAR_WELCOME
            } else {
                MAX_WELCOME
            }
        };
        if let Some(w) = &welcome
            && w.len() > welcome_cap
        {
            return Err(Error::TooLarge("welcome"));
        }
        if welcome_to.len() > MAX_WELCOME_TO {
            return Err(Error::TooLarge("welcome_to"));
        }
        let header = parse_message_header(&bytes).ok_or(Error::BadMessage("commit"))?;
        if header.wire_format != 2 {
            return Err(Error::BadMessage("commit"));
        }
        if header.content_type != 3 {
            return Err(Error::BadMessage("commit"));
        }
        if header.epoch != epoch {
            return Err(Error::BadMessage("commit"));
        }

        let now = self.now();
        let mut st = lock(&self.state);
        let budget = st.budget(org, self.limits);
        let g = st
            .groups
            .get_mut(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        if header.group_id != g.group_id {
            return Err(Error::BadMessage("commit"));
        }
        if !g
            .roster
            .get(&(user.to_owned(), device.to_owned()))
            .is_some_and(|e| !e.guest)
        {
            return Err(Error::NotMember);
        }
        if st.doubt(org, call) {
            return Err(Error::Unsettled);
        }
        if st.attendee(org, call, user) {
            return Err(Error::Attendee);
        }
        let g = st
            .groups
            .get_mut(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        if epoch != g.epoch {
            return Err(Error::Moved(g.epoch));
        }
        // The frame lists the devices the Welcome is for; they must be on the
        // roster. Their pending key packages are welcomed, but nothing is
        // dropped until the byte budget has been checked.
        let mut welcome_devices = vec![];
        let mut welcome_guests = vec![];
        let mut welcomed: Vec<(String, String)> = vec![];
        let mut freed = 0usize;
        for who in welcome_to {
            if let Some(guest) = who.strip_prefix("guest:") {
                let key = (who.clone(), who.clone());
                if g.roster.get(&key).is_some_and(|e| e.guest) && !welcomed.contains(&key) {
                    welcome_guests.push(guest.to_owned());
                    if let Some(p) = g.pending.get(&key) {
                        freed += p.bytes.len();
                    }
                    welcomed.push(key);
                }
            } else if let Some(((u, d), _)) =
                g.roster.iter().find(|((_, d), e)| d == who && !e.guest)
            {
                let key = (u.clone(), d.clone());
                if !welcomed.contains(&key) {
                    welcome_devices.push((u.clone(), d.clone()));
                    if let Some(p) = g.pending.get(&key) {
                        freed += p.bytes.len();
                    }
                    welcomed.push(key);
                }
            }
        }

        // The committer applied its own commit: its own package is spent too.
        let me = (user.to_owned(), device.to_owned());
        if !welcomed.contains(&me)
            && let Some(p) = g.pending.get(&me)
        {
            freed += p.bytes.len();
            welcomed.push(me);
        }

        // The ring keeps the last sixteen within the call's commit bytes,
        // oldest out first; the byte budgets are hard. The new state is
        // checked before anything is dropped or replaced.
        let mut kept = g.commits.len();
        let mut kept_bytes: usize = g.commits.iter().map(|(_, c)| c.len()).sum();
        let mut drop_count = 0;
        let mut dropped = 0usize;
        for (_, c) in &g.commits {
            if kept < COMMITS_KEPT && kept_bytes + bytes.len() <= self.limits.group_commit_bytes {
                break;
            }
            drop_count += 1;
            dropped += c.len();
            kept -= 1;
            kept_bytes -= c.len();
        }
        let old = g.bytes;
        let new = (old + bytes.len()).saturating_sub(freed + dropped);
        if !budget.fits(old, new) {
            return Err(Error::Full);
        }
        if !g.rate.take(now) {
            return Err(Error::RateLimited);
        }
        for key in welcomed {
            g.pending.remove(&key);
        }
        for _ in 0..drop_count {
            g.commits.pop_front();
        }
        g.bytes = new;
        g.commits.push_back((epoch, bytes.clone()));
        g.epoch = epoch + 1;
        g.head_author = Some((user.to_owned(), device.to_owned()));
        g.active_at = now;

        let devices = g.member_recipients(Some((user, device)));
        let guests = g.guests();
        let accepted = Accepted {
            epoch,
            commit: bytes,
            devices,
            guests,
            welcome,
            welcome_devices,
            welcome_guests,
        };
        st.settle(org, old, new);
        Ok(accepted)
    }

    /// The accepted commits after `after` (D 6.2), or [`Error::TooOld`] when
    /// they are older than the ones kept.
    pub fn commits(
        &self,
        org: &str,
        call: &str,
        user: &str,
        device: &str,
        after: u64,
    ) -> Result<CallE2eeCommits, Error> {
        let st = lock(&self.state);
        let g = st
            .groups
            .get(&(org.to_owned(), call.to_owned()))
            .ok_or(Error::NoGroup)?;
        if !g
            .roster
            .get(&(user.to_owned(), device.to_owned()))
            .is_some_and(|e| !e.guest)
        {
            return Err(Error::NotMember);
        }
        if let Some((first, _)) = g.commits.front()
            && after < *first
        {
            return Err(Error::TooOld);
        }
        Ok(CallE2eeCommits {
            group_id: b64(&g.group_id),
            commits: g
                .commits
                .iter()
                .filter(|(e, _)| *e >= after)
                .map(|(e, c)| CallE2eeCommitEntry {
                    epoch: *e,
                    commit: b64(c),
                })
                .collect(),
        })
    }
}

// ------------------------------------------------------------------ parsers

/// The clear part of an MLSMessage (RFC 9420 section 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageHeader {
    pub wire_format: u16,
    pub group_id: Vec<u8>,
    pub epoch: u64,
    pub content_type: u8,
}

/// The fields D 6.5 takes from a KeyPackage: the basic credential's identity
/// and the leaf's signature key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPackageIdentity {
    pub identity: Vec<u8>,
    pub signature_key: Vec<u8>,
}

struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, at: 0 }
    }

    fn u8(&mut self) -> Option<u8> {
        let b = *self.buf.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u64(&mut self) -> Option<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Some(u64::from_be_bytes(a))
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.buf.get(self.at..end)?;
        self.at = end;
        Some(s)
    }

    /// An MLS variable-size integer: 1, 2 or 4 bytes, shortest encoding
    /// (RFC 9420 section 2.1.2).
    fn varint(&mut self) -> Option<usize> {
        let first = self.u8()?;
        let prefix = first >> 6;
        let (len, mut v) = match prefix {
            0 => (1usize, usize::from(first & 0x3f)),
            1 => (2usize, usize::from(first & 0x3f)),
            2 => (4usize, usize::from(first & 0x3f)),
            _ => return None,
        };
        for _ in 1..len {
            v = (v << 8) | usize::from(self.u8()?);
        }
        let min = match len {
            1 => 0,
            2 => 64,
            4 => 16_384,
            _ => unreachable!(),
        };
        (v >= min).then_some(v)
    }

    /// An opaque variable-size vector.
    fn vector(&mut self, max: usize) -> Option<&'a [u8]> {
        let n = self.varint()?;
        if n > max {
            return None;
        }
        self.take(n)
    }

    fn end(&self) -> bool {
        self.at == self.buf.len()
    }
}

/// Parses the clear MLSMessage header and checks the private message's three
/// vectors and tag are there: enough to order a commit, nothing more.
pub fn parse_message_header(raw: &[u8]) -> Option<MessageHeader> {
    let mut r = Reader::new(raw);
    let version = r.u16()?;
    if version != 1 {
        return None;
    }
    let wire_format = r.u16()?;
    if wire_format != 2 {
        return None;
    }
    let group_id = r.vector(255)?.to_vec();
    let epoch = r.u64()?;
    let content_type = r.u8()?;
    if !(1..=3).contains(&content_type) {
        return None;
    }
    // authenticated_data, encrypted_sender_data and ciphertext (with its tag).
    let _ = r.vector(1 << 20)?;
    let _ = r.vector(1 << 20)?;
    if r.vector(MAX_COMMIT)?.len() < TAG_BYTES {
        return None;
    }
    r.end().then_some(MessageHeader {
        wire_format,
        group_id,
        epoch,
        content_type,
    })
}

/// Parses an MLSMessage carrying a KeyPackage (RFC 9420 sections 6 and 10),
/// as the clients send it (`MlsMessageOut` of a key package), to its end:
/// every field is read, the leaf node's credential and signature key are
/// kept, and the rest (keys, capabilities, lifetime, extensions,
/// signatures) is checked for framing only. The server verifies no
/// signature (D 6.5); the clients do.
pub fn parse_key_package(raw: &[u8]) -> Option<KeyPackageIdentity> {
    let mut r = Reader::new(raw);
    // MLSMessage: ProtocolVersion version (uint16, mls10 = 1), WireFormat
    // wire_format (uint16, mls_key_package = 5).
    if r.u16()? != 1 || r.u16()? != 5 {
        return None;
    }
    // KeyPackage.version must equal the MLSMessage's (section 10).
    if r.u16()? != 1 {
        return None;
    }
    // CipherSuite (uint16): the call group's suite,
    // MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519.
    if r.u16()? != 1 {
        return None;
    }
    // HPKEPublicKey init_key<V>: an X25519 key, 32 bytes in suite 0x0001.
    if r.vector(MAX_KEY_PACKAGE)?.len() != 32 {
        return None;
    }
    // LeafNode (section 7.2): encryption_key<V> (X25519), signature_key<V>
    // (Ed25519), both 32 bytes in suite 0x0001.
    if r.vector(MAX_KEY_PACKAGE)?.len() != 32 {
        return None;
    }
    let signature_key = r.vector(MAX_KEY_PACKAGE)?.to_vec();
    if signature_key.len() != 32 {
        return None;
    }
    // Credential (section 5.3): CredentialType credential_type is a uint16;
    // MLS basic credentials only (basic = 0x0001, D 5.2), `opaque
    // identity<V>`.
    if r.u16()? != 1 {
        return None;
    }
    let identity = r.vector(MAX_IDENTITY)?.to_vec();
    if identity.is_empty() {
        return None;
    }
    // Capabilities: versions, cipher_suites, extensions, proposals and
    // credentials, each a vector of uint16 values.
    for _ in 0..5 {
        if r.vector(MAX_KEY_PACKAGE)?.len() % 2 != 0 {
            return None;
        }
    }
    // LeafNodeSource (uint8) of a key package's leaf MUST be key_package (1)
    // (section 10), then Lifetime: uint64 not_before, uint64 not_after.
    if r.u8()? != 1 {
        return None;
    }
    r.u64()?;
    r.u64()?;
    // Extension extensions<V> of the leaf node, its signature<V>, then the
    // key package's own extensions<V> and signature<V>, and nothing after.
    extensions(r.vector(MAX_KEY_PACKAGE)?)?;
    r.vector(MAX_KEY_PACKAGE)?;
    extensions(r.vector(MAX_KEY_PACKAGE)?)?;
    r.vector(MAX_KEY_PACKAGE)?;
    r.end().then_some(KeyPackageIdentity {
        identity,
        signature_key,
    })
}

/// Checks a list of `Extension { uint16 extension_type; opaque
/// extension_data<V>; }` (section 7.2) is framed exactly.
fn extensions(list: &[u8]) -> Option<()> {
    let mut r = Reader::new(list);
    while !r.end() {
        r.u16()?;
        r.vector(MAX_KEY_PACKAGE)?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ManualClock;

    fn varint(n: usize) -> Vec<u8> {
        if n < 64 {
            vec![n as u8]
        } else if n < 16_384 {
            vec![0x40 | (n >> 8) as u8, n as u8]
        } else {
            vec![
                0x80 | (n >> 24) as u8,
                (n >> 16) as u8,
                (n >> 8) as u8,
                n as u8,
            ]
        }
    }

    fn vector(b: &[u8]) -> Vec<u8> {
        let mut v = varint(b.len());
        v.extend_from_slice(b);
        v
    }

    fn private(group: &[u8], epoch: u64, content_type: u8) -> Vec<u8> {
        let mut v = vec![0, 1, 0, 2];
        v.extend(vector(group));
        v.extend(epoch.to_be_bytes());
        v.push(content_type);
        v.extend(varint(0));
        v.extend(varint(0));
        v.extend(vector(&[0u8; 16]));
        v
    }

    /// The parts of a key package message, to build good and bad ones.
    struct Kp<'a> {
        wire_format: u16,
        version: u16,
        suite: u16,
        init_key: Vec<u8>,
        signature_key: &'a [u8],
        credential_type: u16,
        identity: &'a [u8],
        capabilities: Vec<Vec<u8>>,
        leaf_source: u8,
        leaf_extensions: Vec<u8>,
        trailer: Vec<u8>,
    }

    impl<'a> Kp<'a> {
        fn new(identity: &'a str, key: &'a [u8]) -> Self {
            Kp {
                wire_format: 5,
                version: 1,
                suite: 1,
                init_key: vec![1u8; 32],
                signature_key: key,
                credential_type: 1,
                identity: identity.as_bytes(),
                // versions, cipher_suites, extensions, proposals, credentials
                capabilities: vec![vec![0, 1], vec![0, 1], vec![0xf0, 0xc1], vec![], vec![0, 1]],
                leaf_source: 1,
                // One extension: type 0xf0c1, two bytes of data.
                leaf_extensions: vector(&[0xf0, 0xc1, 2, 9, 9]),
                trailer: vec![],
            }
        }

        fn bytes(&self) -> Vec<u8> {
            let mut v = vec![0, 1];
            v.extend(self.wire_format.to_be_bytes());
            v.extend(self.version.to_be_bytes());
            v.extend(self.suite.to_be_bytes());
            v.extend(vector(&self.init_key));
            v.extend(vector(&[2u8; 32])); // encryption_key
            v.extend(vector(self.signature_key));
            v.extend(self.credential_type.to_be_bytes());
            v.extend(vector(self.identity));
            for c in &self.capabilities {
                v.extend(vector(c));
            }
            v.push(self.leaf_source);
            v.extend(0u64.to_be_bytes()); // not_before
            v.extend(u64::MAX.to_be_bytes()); // not_after
            v.extend(&self.leaf_extensions);
            v.extend(vector(&[3u8; 64])); // leaf signature
            v.extend(varint(0)); // key package extensions
            v.extend(vector(&[3u8; 64])); // key package signature
            v.extend(&self.trailer);
            v
        }
    }

    fn key_package(identity: &str, key: &[u8]) -> Vec<u8> {
        Kp::new(identity, key).bytes()
    }

    fn groups() -> (Arc<Groups>, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(1_000_000_000));
        (Groups::new(clock.clone()), clock)
    }

    fn member(g: &Groups, user: &str, device: &str) -> CallE2ee {
        g.join(
            "org",
            "call",
            CALL_E2EE_SUITE,
            user,
            device,
            Some("key".into()),
        )
        .unwrap()
        .0
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(
        g: &Groups,
        user: &str,
        device: &str,
        epoch: u64,
        bytes: Vec<u8>,
        welcome: Option<Vec<u8>>,
        welcome_to: &[String],
    ) -> Result<Accepted, Error> {
        g.commit(
            "org",
            "call",
            user,
            device,
            CommitRequest {
                epoch,
                bytes,
                welcome,
                welcome_to,
            },
        )
    }

    #[test]
    fn the_header_parser_reads_version_format_group_epoch_and_type() {
        let h = parse_message_header(&private(b"0123456789abcdef", 7, 3)).unwrap();
        assert_eq!(h.wire_format, 2);
        assert_eq!(h.group_id, b"0123456789abcdef");
        assert_eq!(h.epoch, 7);
        assert_eq!(h.content_type, 3);
        // Version, wire format, content type and truncation are all refused.
        for bad in [
            vec![0, 2, 0, 2],
            vec![0, 1, 0, 1],
            private(b"g", 0, 4),
            private(b"g", 0, 3)[..10].to_vec(),
            vec![],
        ] {
            assert!(parse_message_header(&bad).is_none(), "{bad:?}");
        }
        // A non-minimal vector length is not the framing language.
        let mut v = private(b"g", 0, 3);
        v[4] = 0x40; // two-byte length for a one-byte group id
        v.insert(5, 1);
        assert!(parse_message_header(&v).is_none());
        // Trailing bytes are a different message.
        let mut v = private(b"g", 0, 3);
        v.push(0);
        assert!(parse_message_header(&v).is_none());
    }

    #[test]
    fn the_key_package_parser_reads_the_basic_credential() {
        let key = [7u8; 32];
        let kp = key_package("u_alice/de_1", &key);
        let p = parse_key_package(&kp).unwrap();
        assert_eq!(p.identity, b"u_alice/de_1");
        assert_eq!(p.signature_key, key);

        // Each field is checked against RFC 9420: the MLSMessage wire format
        // (a bare KeyPackage is not what clients send), the versions, the
        // suite, the uint16 credential type (basic only), the key lengths of
        // suite 0x0001, uint16 capability lists, the key_package leaf
        // source, well-formed extensions and nothing after the signature.
        let bad: [fn(&mut Kp<'_>); 14] = [
            |k| k.wire_format = 2,
            |k| k.wire_format = 1,
            |k| k.version = 2,
            |k| k.suite = 2,
            |k| k.credential_type = 2,
            |k| k.credential_type = 0x0100,
            |k| k.init_key = vec![1u8; 31],
            |k| k.signature_key = &[7u8; 16],
            |k| k.identity = b"",
            |k| k.capabilities[4] = vec![1],
            |k| k.leaf_source = 2,
            |k| k.leaf_source = 3,
            |k| k.leaf_extensions = vector(&[0xf0, 0xc1, 3, 9]),
            |k| k.trailer = vec![0],
        ];
        for (i, change) in bad.iter().enumerate() {
            let mut k = Kp::new("u_alice/de_1", &key);
            change(&mut k);
            assert!(parse_key_package(&k.bytes()).is_none(), "case {i}");
        }
        // The credential type is two bytes: the old one-byte reading of
        // `01` followed by the identity is not a key package.
        let mut one_byte = kp.clone();
        let at = 2 + 2 + 2 + 2 + 33 + 33 + 33;
        assert_eq!(one_byte[at..at + 2], [0, 1]);
        one_byte.remove(at);
        assert!(parse_key_package(&one_byte).is_none());
        for n in 0..kp.len() {
            assert!(parse_key_package(&kp[..n]).is_none(), "truncated at {n}");
        }
    }

    #[test]
    fn the_group_is_created_once_and_the_epoch_moves_by_compare_and_set() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        assert_eq!(a.epoch, 0);
        assert_eq!(unb64(&a.group_id).unwrap().len(), 16);
        let (b, added) = g
            .join("org", "call", CALL_E2EE_SUITE, "u_b", "d_b", None)
            .unwrap();
        assert!(added);
        assert_eq!(b.group_id, a.group_id);
        let group = unb64(&a.group_id).unwrap();

        let ok = commit(&g, "u_a", "d_a", 0, private(&group, 0, 3), None, &[]).unwrap();
        assert_eq!(ok.epoch, 0);
        assert_eq!(ok.devices, vec![("u_b".to_owned(), "d_b".to_owned())]);
        assert_eq!(
            commit(&g, "u_a", "d_a", 0, private(&group, 0, 3), None, &[]),
            Err(Error::Moved(1))
        );
        // Only a member device commits, and only for this group and epoch.
        assert_eq!(
            commit(&g, "u_x", "d_x", 1, private(&group, 1, 3), None, &[]),
            Err(Error::NotMember)
        );
        assert_eq!(
            commit(
                &g,
                "u_a",
                "d_a",
                1,
                private(b"another group", 1, 3),
                None,
                &[]
            ),
            Err(Error::BadMessage("commit"))
        );
        assert_eq!(
            commit(&g, "u_a", "d_a", 1, private(&group, 2, 3), None, &[]),
            Err(Error::BadMessage("commit"))
        );
    }

    #[test]
    fn two_commits_are_both_returned_after_zero() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let group = unb64(&a.group_id).unwrap();
        commit(&g, "u_a", "d_a", 0, private(&group, 0, 3), None, &[]).unwrap();
        assert_eq!(
            g.commits("org", "call", "u_a", "d_a", 0)
                .unwrap()
                .commits
                .len(),
            1,
            "the first commit is kept"
        );
        commit(&g, "u_b", "d_b", 1, private(&group, 1, 3), None, &[]).unwrap();
        let page = g.commits("org", "call", "u_a", "d_a", 0).unwrap();
        let epochs: Vec<u64> = page.commits.iter().map(|c| c.epoch).collect();
        assert_eq!(epochs, vec![0, 1], "{page:?}");
    }

    #[test]
    fn the_last_sixteen_commits_are_kept_and_older_ones_are_gone() {
        let (g, clock) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let group = unb64(&a.group_id).unwrap();
        for epoch in 0..18 {
            // Within the call's ten commits a second.
            clock.advance(100_000);
            commit(
                &g,
                "u_a",
                "d_a",
                epoch,
                private(&group, epoch, 3),
                None,
                &[],
            )
            .unwrap();
        }
        assert!(matches!(
            g.commits("org", "call", "u_a", "d_a", 0),
            Err(Error::TooOld)
        ));
        let page = g.commits("org", "call", "u_a", "d_a", 2).unwrap();
        let epochs: Vec<u64> = page.commits.iter().map(|c| c.epoch).collect();
        assert_eq!(epochs, (2..18).collect::<Vec<_>>());
        assert_eq!(
            g.commits("org", "call", "u_b", "d_b", 17)
                .unwrap()
                .commits
                .len(),
            1
        );
    }

    #[test]
    fn pending_key_packages_expire_after_sixty_seconds() {
        let (g, clock) = groups();
        member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let kp = key_package("u_b/d_b", &[9u8; 32]);
        g.key_package("org", "call", "u_b", "d_b", kp.clone())
            .unwrap();
        assert_eq!(g.roster("org", "call").len(), 2);
        clock.advance(59_000_000);
        assert!(g.admit_guest("org", "call", "cg_1").is_some());
        clock.advance(2_000_000);
        let (kp_left, _, _) = {
            let a = g.admit_guest("org", "call", "cg_1").unwrap();
            (a.key_package, a.identity, a.devices)
        };
        assert!(kp_left.is_none());
        // A package left for a guest nobody admits also expires.
        let guest = g
            .guest_key_package(
                "org",
                "call",
                "cg_2",
                key_package("guest:cg_2", &[1u8; 32]),
                "key".into(),
                false,
            )
            .unwrap();
        assert!(guest.is_none());
        clock.advance(GUEST_PENDING_US + 1_000_000);
        g.admit_guest("org", "call", "cg_2").unwrap();
        let guest = g
            .roster("org", "call")
            .into_iter()
            .find(|r| r.user == "guest:cg_2")
            .expect("admitted, still joining");
        assert!(guest.identity_key.is_none(), "its package expired");
        let _ = kp;
    }

    #[test]
    fn limits_and_sizes_are_enforced() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let group = unb64(&a.group_id).unwrap();
        let kp = key_package("u_b/d_b", &[9u8; 32]);
        assert_eq!(
            g.key_package("org", "call", "u_b", "d_b", vec![0; MAX_KEY_PACKAGE + 1],),
            Err(Error::TooLarge("key_package"))
        );
        assert!(
            g.key_package("org", "call", "u_b", "d_b", kp.clone())
                .is_ok()
        );
        // One pending per device: a new one replaces it, not adds to it.
        assert!(g.key_package("org", "call", "u_b", "d_b", kp).is_ok());
        assert_eq!(
            commit(&g, "u_a", "d_a", 0, vec![0; MAX_COMMIT + 1], None, &[]),
            Err(Error::TooLarge("commit"))
        );
        assert_eq!(
            commit(
                &g,
                "u_a",
                "d_a",
                0,
                private(&group, 0, 3),
                Some(vec![0; MAX_WELCOME + 1]),
                &[]
            ),
            Err(Error::TooLarge("welcome"))
        );
        assert_eq!(
            commit(
                &g,
                "u_a",
                "d_a",
                0,
                private(&group, 0, 3),
                None,
                &vec!["x".into(); MAX_WELCOME_TO + 1]
            ),
            Err(Error::TooLarge("welcome_to"))
        );
        // The suite is fixed, never downgraded.
        assert_eq!(
            g.join("org", "other", "mls1-0x0004", "u_a", "d_a", None),
            Err(Error::UnknownSuite)
        );
        // A group id is exactly sixteen bytes.
        assert_eq!(
            g.create("org", "none", "AAAA", None, "u_a", "d_a", None),
            Err(Error::BadGroupId)
        );
    }

    #[test]
    fn only_the_creator_confirms_the_group_and_a_lost_race_reports_the_epoch() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let group = a.group_id.clone();
        assert_eq!(
            g.create("org", "call", &group, None, "u_a", "d_a", None)
                .map(|c| c.epoch),
            Ok(0)
        );
        assert_eq!(
            g.create("org", "call", &group, None, "u_b", "d_b", None),
            Err(Error::Moved(0))
        );
        assert_eq!(
            g.create("org", "call", &b64(&[1u8; 16]), None, "u_a", "d_a", None),
            Err(Error::Moved(0))
        );
    }

    #[test]
    fn the_roster_lists_devices_with_their_keys_and_prunes_the_gone() {
        let (g, _) = groups();
        member(&g, "u_a", "d_a");
        g.join(
            "org",
            "call",
            CALL_E2EE_SUITE,
            "u_b",
            "d_b",
            Some("b".into()),
        )
        .unwrap();
        g.admit_guest("org", "call", "cg_1");
        let roster = g.roster("org", "call");
        assert_eq!(roster.len(), 3);
        assert_eq!(roster[0].user, "u_a");
        assert_eq!(roster[1].identity_key.as_deref(), Some("b"));
        assert_eq!(roster[2].user, "guest:cg_1");
        g.prune("org", "call", &["u_a".into()], &["cg_1".into()]);
        let roster = g.roster("org", "call");
        assert_eq!(roster.len(), 2);
        assert!(roster.iter().all(|r| r.user != "u_b"));
        g.prune("org", "call", &["u_a".into()], &[]);
        assert!(
            g.roster("org", "call")
                .iter()
                .all(|r| r.user != "guest:cg_1")
        );
        g.end("org", "call");
        assert!(g.roster("org", "call").is_empty());
        assert!(!g.on("org", "call"));
    }

    #[test]
    fn a_welcome_goes_to_the_named_roster_entries_and_is_not_kept() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        member(&g, "u_c", "d_c");
        g.admit_guest("org", "call", "cg_1");
        let group = unb64(&a.group_id).unwrap();
        let ok = commit(
            &g,
            "u_a",
            "d_a",
            0,
            private(&group, 0, 3),
            Some(vec![1, 2, 3]),
            &["d_c".into(), "guest:cg_1".into(), "d_unknown".into()],
        )
        .unwrap();
        assert_eq!(
            ok.welcome_devices,
            vec![("u_c".to_owned(), "d_c".to_owned())]
        );
        assert_eq!(ok.welcome_guests, vec!["cg_1".to_owned()]);
        assert_eq!(ok.welcome, Some(vec![1, 2, 3]));
        assert!(ok.devices.iter().all(|(u, _)| u != "u_a"));
        assert!(ok.devices.iter().any(|(u, _)| u == "u_b"));
        assert_eq!(ok.guests, vec!["cg_1".to_owned()]);
        let page = g.commits("org", "call", "u_a", "d_a", 0).unwrap();
        assert_eq!(page.commits.len(), 1);
    }

    // ------------------------------------------- resetting an orphaned group

    /// Three devices; `d_a` committed an epoch nobody else can apply, so the
    /// group is at epoch 1 with `d_a` as head author.
    fn orphaned() -> (Arc<Groups>, Arc<ManualClock>, String) {
        let (g, clock) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        member(&g, "u_c", "d_c");
        let group = unb64(&a.group_id).unwrap();
        commit(&g, "u_a", "d_a", 0, private(&group, 0, 3), None, &[]).unwrap();
        (g, clock, a.group_id)
    }

    fn post_kp(g: &Groups, user: &str, device: &str) {
        g.key_package("org", "call", user, device, kp_of(user, device))
            .unwrap();
    }

    fn claim(
        g: &Groups,
        new: &[u8; 16],
        replaces: &str,
        user: &str,
        device: &str,
    ) -> Result<Created, Error> {
        g.create("org", "call", &b64(new), Some(replaces), user, device, None)
    }

    #[test]
    fn an_orphaned_group_is_reset_by_a_device_waiting_with_a_key_package() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        let new = [7u8; 16];
        let c = claim(&g, &new, &old, "u_b", "d_b").unwrap();
        assert_eq!(c.epoch, 0);
        let r = c.reset.unwrap();
        assert_eq!(
            r.devices,
            vec![
                ("u_a".to_owned(), "d_a".to_owned()),
                ("u_c".to_owned(), "d_c".to_owned())
            ]
        );
        let kept: Vec<_> = r.key_packages.iter().map(|k| k.device.as_str()).collect();
        assert_eq!(kept, vec!["d_c"], "the claimant's own package is spent");
        assert_eq!(r.key_packages[0].bytes, kp_of("u_c", "d_c"));
        let now = g.group("org", "call").unwrap();
        assert_eq!(now.group_id, b64(&new));
        assert_eq!(now.epoch, 0);
        // The old commits are gone, the roster stays.
        assert_eq!(g.roster("org", "call").len(), 3);
        assert_eq!(
            g.commits("org", "call", "u_b", "d_b", 0)
                .unwrap()
                .commits
                .len(),
            0
        );
        // Idempotent for the claimant, then 409 for anyone else.
        assert_eq!(
            g.create("org", "call", &b64(&new), None, "u_b", "d_b", None)
                .map(|c| (c.epoch, c.reset.is_some())),
            Ok((0, false))
        );
        assert_eq!(
            claim(&g, &[8u8; 16], &b64(&new), "u_c", "d_c"),
            Err(Error::Moved(0)),
            "the new creator has no package, so the group is not orphaned"
        );
    }

    #[test]
    fn a_live_member_without_a_key_package_blocks_the_reset() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_b", "d_b");
        clock.advance(RESET_AFTER_US);
        // `d_c` is not the head author and posted nothing: it may be fine.
        assert_eq!(
            claim(&g, &[7u8; 16], &old, "u_b", "d_b"),
            Err(Error::Moved(1))
        );
        assert_eq!(g.group("org", "call").unwrap().group_id, old);
    }

    #[test]
    fn an_expired_key_package_does_not_count() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_c", "d_c");
        post_kp(&g, "u_b", "d_b");
        clock.advance(PENDING_US - 1);
        // A replacement keeps the first arrival time, so `d_b` has waited.
        post_kp(&g, "u_b", "d_b");
        clock.advance(2);
        // `d_c`'s package is a minute old now.
        assert_eq!(
            claim(&g, &[7u8; 16], &old, "u_b", "d_b"),
            Err(Error::Moved(1))
        );
    }

    #[test]
    fn a_wrong_old_id_a_reused_id_or_a_claimant_without_a_package_is_refused() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        let other = b64(&[1u8; 16]);
        assert_eq!(
            claim(&g, &[7u8; 16], &other, "u_b", "d_b"),
            Err(Error::Moved(1))
        );
        let same = unb64(&old).unwrap().try_into().unwrap();
        assert_eq!(claim(&g, &same, &old, "u_b", "d_b"), Err(Error::Moved(1)));
        assert_eq!(
            claim(&g, &[7u8; 16], &old, "u_a", "d_a"),
            Err(Error::Moved(1)),
            "the head author has no package of its own"
        );
        assert_eq!(
            g.create("org", "call", "AAAA", Some(&old), "u_b", "d_b", None),
            Err(Error::BadGroupId)
        );
        assert_eq!(
            g.create(
                "org",
                "none",
                &b64(&[7u8; 16]),
                Some(&old),
                "u_b",
                "d_b",
                None
            ),
            Err(Error::NoGroup)
        );
        assert!(g.group("org", "call").is_some_and(|e| e.group_id == old));
    }

    #[test]
    fn the_head_author_may_claim_when_it_waits_with_a_package_too() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_a", "d_a");
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        let r = claim(&g, &[7u8; 16], &old, "u_a", "d_a")
            .unwrap()
            .reset
            .unwrap();
        assert_eq!(r.key_packages.len(), 2);
    }

    #[test]
    fn a_reset_drops_admitted_guests_packages_keeps_waiting_ones_and_settles_bytes() {
        let (g, clock, old) = orphaned();
        g.admit_guest("org", "call", "cg_1");
        g.guest_key_package(
            "org",
            "call",
            "cg_2",
            key_package("guest:cg_2", &[2u8; 32]),
            "k".into(),
            false,
        )
        .unwrap();
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        let r = claim(&g, &[7u8; 16], &old, "u_b", "d_b")
            .unwrap()
            .reset
            .unwrap();
        assert_eq!(r.guests, vec!["cg_1".to_owned()]);
        assert!(r.key_packages.iter().all(|k| !k.user.starts_with("guest:")));
        let a = g.admit_guest("org", "call", "cg_2").unwrap();
        assert!(a.key_package.is_some(), "a waiting guest's package stays");
        let st = lock(&g.state);
        let held: usize = st.groups.values().map(|g| g.bytes).sum();
        assert_eq!(st.total_bytes, held);
        assert_eq!(held, kp_of("u_c", "d_c").len());
    }

    #[test]
    fn a_reset_is_refused_while_the_group_took_a_commit_within_ten_seconds() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US - 1);
        assert_eq!(
            claim(&g, &[7u8; 16], &old, "u_b", "d_b"),
            Err(Error::Moved(1)),
            "the last commit is under ten seconds old"
        );
        clock.advance(1);
        assert!(claim(&g, &[7u8; 16], &old, "u_b", "d_b").is_ok());
    }

    #[test]
    fn a_reset_is_refused_until_the_claimants_package_has_waited_ten_seconds() {
        let (g, clock, old) = orphaned();
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        post_kp(&g, "u_b", "d_b");
        assert_eq!(
            claim(&g, &[7u8; 16], &old, "u_b", "d_b"),
            Err(Error::Moved(1)),
            "the claimant's package is fresh, however old the group is"
        );
        clock.advance(RESET_AFTER_US);
        // The package was replaced: the wait counts from the first arrival.
        post_kp(&g, "u_b", "d_b");
        assert!(claim(&g, &[7u8; 16], &old, "u_b", "d_b").is_ok());
    }

    #[test]
    fn a_device_that_commits_drops_its_own_pending_package() {
        let (g, _, _) = orphaned();
        post_kp(&g, "u_b", "d_b");
        let group = unb64(&g.group("org", "call").unwrap().group_id).unwrap();
        commit(&g, "u_b", "d_b", 1, private(&group, 1, 3), None, &[]).unwrap();
        let st = lock(&g.state);
        let grp = st.groups.values().next().unwrap();
        assert!(grp.pending.is_empty());
        assert_eq!(
            grp.bytes,
            grp.commits.iter().map(|(_, c)| c.len()).sum::<usize>()
        );
    }

    #[test]
    fn the_commits_page_carries_the_current_group_id() {
        let (g, clock, old) = orphaned();
        let page = g.commits("org", "call", "u_b", "d_b", 0).unwrap();
        assert_eq!(page.group_id, old);
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        clock.advance(RESET_AFTER_US);
        claim(&g, &[7u8; 16], &old, "u_b", "d_b").unwrap();
        let page = g.commits("org", "call", "u_c", "d_c", 0).unwrap();
        assert_eq!(page.group_id, b64(&[7u8; 16]));
    }

    #[test]
    fn a_reset_purges_expired_packages_guests_included() {
        let (g, clock, old) = orphaned();
        g.guest_key_package(
            "org",
            "call",
            "cg_2",
            key_package("guest:cg_2", &[2u8; 32]),
            "k".into(),
            false,
        )
        .unwrap();
        post_kp(&g, "u_b", "d_b");
        post_kp(&g, "u_c", "d_c");
        // The members keep refreshing their packages (each keeps its first
        // arrival time) while the guest's one runs out.
        let mut left = GUEST_PENDING_US;
        while left > 0 {
            let step = left.min(PENDING_US / 2);
            clock.advance(step);
            left -= step;
            post_kp(&g, "u_b", "d_b");
            post_kp(&g, "u_c", "d_c");
        }
        claim(&g, &[7u8; 16], &old, "u_b", "d_b").unwrap();
        assert!(
            g.admit_guest("org", "call", "cg_2")
                .unwrap()
                .key_package
                .is_none(),
            "the expired guest package did not survive the reset"
        );
    }

    // ------------------------------------------- the security review (B)

    fn limited(limits: Limits) -> (Arc<Groups>, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(1_000_000_000));
        (Groups::with_limits(clock.clone(), limits), clock)
    }

    fn join_in(g: &Groups, org: &str, call: &str, user: &str, device: &str) -> CallE2ee {
        g.join(org, call, CALL_E2EE_SUITE, user, device, None)
            .unwrap()
            .0
    }

    fn kp_of(user: &str, device: &str) -> Vec<u8> {
        key_package(&format!("{user}/{device}"), &[9u8; 32])
    }

    #[test]
    fn a_key_package_records_its_signature_key_as_the_identity() {
        let (g, _) = groups();
        join_in(&g, "org", "call", "u_a", "d_a");
        join_in(&g, "org", "call", "u_b", "d_b");
        g.key_package(
            "org",
            "call",
            "u_b",
            "d_b",
            key_package("u_b/d_b", &[7u8; 32]),
        )
        .unwrap();
        let b = g
            .roster("org", "call")
            .into_iter()
            .find(|r| r.device == "d_b")
            .unwrap();
        assert_eq!(b.identity_key, Some(b64(&[7u8; 32])));
    }

    #[test]
    fn the_byte_budget_counts_the_groups_own_bytes() {
        let n = kp_of("u_b", "d_b").len();
        let budget = 2 * n + n / 2;
        let (g, _) = limited(Limits {
            total_bytes: budget,
            org_bytes: budget,
            ..Limits::default()
        });
        for (u, d) in [
            ("u_a", "d_a"),
            ("u_b", "d_b"),
            ("u_c", "d_c"),
            ("u_d", "d_d"),
        ] {
            join_in(&g, "org", "call", u, d);
        }
        g.key_package("org", "call", "u_b", "d_b", kp_of("u_b", "d_b"))
            .unwrap();
        g.key_package("org", "call", "u_c", "d_c", kp_of("u_c", "d_c"))
            .unwrap();
        // A third does not fit: the oldest pending package makes room.
        g.key_package("org", "call", "u_d", "d_d", kp_of("u_d", "d_d"))
            .unwrap();
        assert!(g.held() <= budget, "held {} over {budget}", g.held());
        assert_eq!(g.held(), 2 * n);
    }

    #[test]
    fn expired_packages_are_released_from_the_budget() {
        let (g, clock) = groups();
        for (u, d) in [("u_a", "d_a"), ("u_b", "d_b"), ("u_c", "d_c")] {
            join_in(&g, "org", "call", u, d);
        }
        let n = kp_of("u_b", "d_b").len();
        g.key_package("org", "call", "u_b", "d_b", kp_of("u_b", "d_b"))
            .unwrap();
        clock.advance(PENDING_US + 1);
        g.key_package("org", "call", "u_c", "d_c", kp_of("u_c", "d_c"))
            .unwrap();
        assert_eq!(g.held(), n, "the expired package is no longer held");
        g.end("org", "call");
        assert_eq!(g.held(), 0, "nothing is held once the call ends");
    }

    #[test]
    fn a_waiting_guests_package_lives_as_long_as_it_may_wait() {
        let (g, clock) = groups();
        join_in(&g, "org", "call", "u_a", "d_a");
        g.guest_key_package(
            "org",
            "call",
            "cg_1",
            key_package("guest:cg_1", &[1u8; 32]),
            "key".into(),
            false,
        )
        .unwrap();
        // A member admits it after ninety seconds of the two minutes.
        clock.advance(90_000_000);
        let a = g.admit_guest("org", "call", "cg_1").unwrap();
        assert!(a.key_package.is_some(), "the package waited with the guest");
    }

    #[test]
    fn one_organisation_cannot_hold_every_group() {
        let (g, _) = limited(Limits {
            org_groups: 2,
            ..Limits::default()
        });
        join_in(&g, "org_a", "c1", "u_a", "d_a");
        join_in(&g, "org_a", "c2", "u_a", "d_a");
        assert_eq!(
            g.join("org_a", "c3", CALL_E2EE_SUITE, "u_a", "d_a", None),
            Err(Error::Full)
        );
        assert_eq!(
            g.create("org_a", "c4", &b64(&[1u8; 16]), None, "u_a", "d_a", None),
            Err(Error::Full)
        );
        join_in(&g, "org_b", "c1", "u_a", "d_a");
        // An ended call frees its place.
        g.end("org_a", "c1");
        join_in(&g, "org_a", "c3", "u_a", "d_a");
    }

    #[test]
    fn one_organisation_cannot_hold_every_byte() {
        let n = kp_of("u_b", "d_b").len();
        let (g, _) = limited(Limits {
            org_bytes: n + n / 2,
            ..Limits::default()
        });
        for call in ["c1", "c2"] {
            join_in(&g, "org_a", call, "u_a", "d_a");
            join_in(&g, "org_a", call, "u_b", "d_b");
        }
        join_in(&g, "org_b", "c1", "u_a", "d_a");
        join_in(&g, "org_b", "c1", "u_b", "d_b");
        g.key_package("org_a", "c1", "u_b", "d_b", kp_of("u_b", "d_b"))
            .unwrap();
        assert_eq!(
            g.key_package("org_a", "c2", "u_b", "d_b", kp_of("u_b", "d_b")),
            Err(Error::Full)
        );
        g.key_package("org_b", "c1", "u_b", "d_b", kp_of("u_b", "d_b"))
            .unwrap();
    }

    #[test]
    fn a_call_keeps_a_bounded_number_of_commit_bytes() {
        let one = private(&[0u8; 16], 0, 3).len();
        let (g, _) = limited(Limits {
            group_commit_bytes: 3 * one,
            ..Limits::default()
        });
        let a = join_in(&g, "org", "call", "u_a", "d_a");
        let group = unb64(&a.group_id).unwrap();
        for epoch in 0..5 {
            commit(
                &g,
                "u_a",
                "d_a",
                epoch,
                private(&group, epoch, 3),
                None,
                &[],
            )
            .unwrap();
        }
        assert!(matches!(
            g.commits("org", "call", "u_a", "d_a", 0),
            Err(Error::TooOld)
        ));
        let kept: Vec<u64> = g
            .commits("org", "call", "u_a", "d_a", 2)
            .unwrap()
            .commits
            .iter()
            .map(|c| c.epoch)
            .collect();
        assert_eq!(kept, vec![2, 3, 4]);
        assert_eq!(g.held(), 3 * one);
    }

    #[test]
    fn only_a_commit_that_wins_the_epoch_spends_the_calls_rate() {
        let (g, _) = groups();
        let a = member(&g, "u_a", "d_a");
        member(&g, "u_b", "d_b");
        let group = unb64(&a.group_id).unwrap();
        for _ in 0..50 {
            assert_eq!(
                commit(&g, "u_b", "d_b", 9, private(&group, 9, 3), None, &[]),
                Err(Error::Moved(0))
            );
        }
        for epoch in 0..u64::from(COMMIT_BURST) {
            commit(
                &g,
                "u_a",
                "d_a",
                epoch,
                private(&group, epoch, 3),
                None,
                &[],
            )
            .unwrap();
        }
        let next = u64::from(COMMIT_BURST);
        assert_eq!(
            commit(&g, "u_a", "d_a", next, private(&group, next, 3), None, &[]),
            Err(Error::RateLimited)
        );
    }

    // ------------------------------------------------ reads that fail or race

    fn seen(people: &[&str], stage: Option<&[&str]>) -> Seen {
        let own = |l: &[&str]| l.iter().map(|u| (*u).to_owned()).collect::<Vec<_>>();
        Seen {
            people: own(people),
            guests: vec![],
            stage: stage.map(own),
            ended: false,
        }
    }

    fn commits(g: &Groups, user: &str, device: &str, group: &CallE2ee) -> Result<Accepted, Error> {
        let id = unb64(&group.group_id).unwrap();
        commit(
            g,
            user,
            device,
            group.epoch,
            private(&id, group.epoch, 3),
            None,
            &[],
        )
    }

    fn broken() -> crate::store::Result<Seen> {
        Err(crate::store::StoreError::NotFound("the table".into()))
    }

    /// Two commits close together: the first reads, the second reads and
    /// writes, then the first writes what it read before.
    #[test]
    fn a_stage_read_before_a_change_never_lands_on_top_of_it() {
        const BOTH: &[&str] = &["u_a", "u_b"];
        for (old, new) in [(BOTH, &["u_a"][..]), (&["u_a"][..], BOTH)] {
            let (g, _) = groups();
            member(&g, "u_a", "d_a");
            let e2ee = member(&g, "u_b", "d_b");
            g.follow("org", "call", || {
                g.follow("org", "call", || Ok(seen(BOTH, Some(new))));
                Ok(seen(BOTH, Some(old)))
            });
            let on_stage = new.contains(&"u_b");
            assert_eq!(g.is_attendee("org", "call", "u_b"), !on_stage);
            assert_eq!(commits(&g, "u_b", "d_b", &e2ee).is_ok(), on_stage);
        }
    }

    /// The same for who is in the call: a device that joined meanwhile stays.
    #[test]
    fn a_roster_read_before_a_join_does_not_take_the_new_device_off() {
        let (g, _) = groups();
        member(&g, "u_a", "d_a");
        g.follow("org", "call", || {
            g.follow("org", "call", || Ok(seen(&["u_a", "u_b"], None)));
            member(&g, "u_b", "d_b");
            Ok(seen(&["u_a"], None))
        });
        assert!(g.member("org", "call", "u_b", "d_b"));
    }

    /// A read that started before the call ended leaves nothing behind.
    #[test]
    fn a_stage_read_before_the_end_does_not_outlive_the_call() {
        let (g, _) = groups();
        member(&g, "u_a", "d_a");
        g.follow("org", "call", || {
            g.end("org", "call");
            Ok(seen(&["u_a"], Some(&["u_a"])))
        });
        assert!(!g.is_attendee("org", "call", "u_b"), "a stage was kept");
        assert!(lock(&g.state).stages.is_empty());
    }

    #[test]
    fn a_failed_read_makes_no_presenter_and_takes_no_device_off() {
        let (g, _) = groups();
        member(&g, "u_a", "d_a");
        let e2ee = member(&g, "u_b", "d_b");
        let both = &["u_a", "u_b"][..];
        assert!(g.follow("org", "call", || Ok(seen(both, Some(&["u_a"])))));
        assert!(!g.follow("org", "call", broken));
        assert!(g.is_attendee("org", "call", "u_b"));
        assert!(commits(&g, "u_b", "d_b", &e2ee).is_err());
        assert!(g.member("org", "call", "u_a", "d_a"));
        assert!(g.member("org", "call", "u_b", "d_b"));
        // The next read that works settles it.
        assert!(g.follow("org", "call", || Ok(seen(both, Some(both)))));
        assert!(commits(&g, "u_b", "d_b", &e2ee).is_ok());
    }

    /// Nothing was known of the call yet: it is not taken for a meeting.
    #[test]
    fn a_first_read_that_fails_is_not_a_meeting() {
        let (g, _) = groups();
        assert!(!g.follow("org", "call", broken));
        let e2ee = member(&g, "u_b", "d_b");
        assert!(commits(&g, "u_b", "d_b", &e2ee).is_err());
        // A meeting it was known to be stays one.
        let (g, _) = groups();
        assert!(g.follow("org", "call", || Ok(seen(&["u_b"], None))));
        let e2ee = member(&g, "u_b", "d_b");
        assert!(!g.follow("org", "call", broken));
        assert!(commits(&g, "u_b", "d_b", &e2ee).is_ok());
    }

    #[test]
    fn asking_which_calls_live_holds_no_lock() {
        let (g, _) = groups();
        member(&g, "u_a", "d_a");
        let free = std::cell::Cell::new(false);
        g.retain_live("org", |_| {
            let (g, (tx, rx)) = (g.clone(), std::sync::mpsc::channel());
            std::thread::spawn(move || {
                g.on("org", "call");
                let _ = tx.send(());
            });
            free.set(rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
            true
        });
        assert!(free.get(), "the groups were locked during the read");
        assert!(g.on("org", "call"));
    }
}
