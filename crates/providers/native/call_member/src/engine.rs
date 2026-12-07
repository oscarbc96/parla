//! The member engine: a call's MLS session for one signed-in device, as `step(state, now,
//! input) -> effects` (the shape of the desktop call session's step function).
//!
//! # What the driver does
//!
//! The driver (the desktop call engine or the browser app) owns the sockets, the clock and
//! the timer. It
//!
//! - sends [`Input::Roster`] with the call's roster before anything else, and again on every
//!   `call_updated`;
//! - turns the event socket's key frames into inputs ([`crate::wire::input_of`]);
//! - runs each request effect and answers it: [`Effect::ClaimGroup`] with
//!   [`Input::GroupClaimed`], [`Effect::PostCommit`] with [`Input::CommitAnswer`] or
//!   [`Input::CommitFailed`], [`Effect::FetchCommits`] with [`Input::Commits`] or
//!   [`Input::FetchFailed`] (a request left unanswered keeps the engine waiting);
//! - installs every [`Effect::Keys`] in its frame keys, and clears them on
//!   [`Effect::Removed`];
//! - arms one timer for the latest [`Effect::Wake`] (`None` cancels it) and sends
//!   [`Input::Wake`] when it fires; `now` is any monotonic [`Duration`], the same clock for
//!   every call.
//!
//! # What the engine does (design doc `docs/specs/2026-11-27-call-e2ee-design.md`)
//!
//! - **Joining** (6.2): the first device claims the group and is alone in epoch 0; any other
//!   sends a key package and joins from the Welcome, buffering commits that come first.
//! - **Following** (5.4, 5.5): applies each commit made in its epoch, fetches the missing ones
//!   after a gap or a reconnect, and joins again with a new key package when they are gone
//!   (`410`) or do not apply, at most four times a minute (the server takes five).
//! - **Committing** (5.3): the committer is the lowest leaf of a member device still on the
//!   roster. It waits 200 ms after the first pending key package to batch joins, removes a
//!   device that left at once, removes a leaf of no roster entry after 5 seconds (7.2) and
//!   replaces the old leaf of a device that joined again, all in one commit. If a pending
//!   change is not committed within 3 seconds the next device in leaf order commits it, and
//!   so on round the order. A commit that loses the epoch race is dropped and the winner's
//!   applied. Each device re-keys its own leaf every hour.
//! - **Checking** (7.2): a key package is added only if its key is the roster entry's
//!   (or, for a device not on the roster, the key the server vouched for).
//!
//! The only deadline the engine ever asks for is the next moment one of those rules applies;
//! with nothing pending that is the hourly re-key.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use parla_call_crypto::committer::{self, FAILOVER, UNKNOWN_DEVICE_GRACE};
use parla_call_crypto::{
    CallContext, CallGroup, DeviceKey, EpochKeys, Identity, IdentityError, PendingJoin,
    RosterEntry, RosterLeaf, SafetyCode,
};

pub use parla_call_crypto::committer::BATCH_WAIT;

/// Key packages one commit adds at most.
pub const MAX_ADDS_PER_COMMIT: usize = 50;
/// How often a device re-keys its own leaf (design doc 5.3).
pub const REKEY_INTERVAL: Duration = Duration::from_secs(3600);
/// Key packages the engine sends by itself per [`REJOIN_WINDOW`], after the first (the
/// server takes five a minute, one is left for [`Input::Retry`]).
const AUTO_REJOINS: usize = 4;
const REJOIN_WINDOW: Duration = Duration::from_secs(60);
/// Commits kept while waiting for a Welcome (the server keeps sixteen).
const MAX_BUFFERED: usize = 16;
/// Key packages kept waiting to be added, and for how long (the server drops them at 60 s).
const MAX_PENDING: usize = 256;
const PENDING_TTL: Duration = Duration::from_secs(60);

/// What the engine needs to start.
pub struct Config {
    /// This device's call identity key (registered with
    /// `PUT /devices/current/call-identity`).
    pub device: DeviceKey,
    pub user_id: String,
    pub device_id: String,
    /// The organisation, call and server the Welcome and the group must name.
    pub context: CallContext,
    /// The group id of the join answer's `e2ee` object.
    pub group_id: Vec<u8>,
    /// True when the join request said `create` (no device has the group yet): the engine
    /// claims it first, and joins instead when another device was faster.
    pub claim_group: bool,
    /// How often to re-key this device's own leaf; `None` never.
    pub rekey_every: Option<Duration>,
}

/// One device of the call's roster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RosterDevice {
    pub user: String,
    /// `guest:<id>` for a guest.
    pub device: String,
    /// Its call identity key; `None` until it registered one.
    pub identity_key: Option<Vec<u8>>,
}

/// The answer to claiming the group's creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupClaim {
    /// This device creates the group (epoch 0, alone in it).
    Created,
    /// Another device has it, now at `epoch`: join with a key package.
    Taken { epoch: u64 },
}

/// A commit to post (`POST /e2ee/commits`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingCommit {
    /// The epoch it was made in, which the server compares and sets.
    pub epoch: u64,
    pub commit: Vec<u8>,
    pub welcome: Option<Vec<u8>>,
    /// The devices (`de_...`) or guests (`guest:<id>`) the Welcome is for.
    pub welcome_to: Vec<String>,
}

/// The server's answer to a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitAnswer {
    /// `204`.
    Accepted,
    /// `409`: another commit won; the group is now at `epoch`.
    Moved { epoch: u64 },
}

/// The accepted commits after an epoch, oldest first: `(epoch made in, bytes)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitsAfter {
    Commits(Vec<(u64, Vec<u8>)>),
    /// `410`: older than the server keeps.
    Gone,
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Start: claim the group or send a key package.
    Begin,
    GroupClaimed(GroupClaim),
    /// The call's roster (every device in the call's group, guests too).
    Roster(Vec<RosterDevice>),
    /// `call_e2ee_key_package`: a device asks to be added.
    KeyPackage {
        user: String,
        device: String,
        key_package: Vec<u8>,
        /// The key the server vouches for, for a device that is not on the roster.
        identity_key: Option<Vec<u8>>,
    },
    /// `call_e2ee_commit`: another device's accepted commit, made in `epoch`.
    Commit {
        epoch: u64,
        commit: Vec<u8>,
    },
    /// `call_e2ee_welcome` naming this device.
    Welcome {
        epoch: u64,
        welcome: Vec<u8>,
    },
    CommitAnswer(CommitAnswer),
    /// The commit could not be posted (no answer, an error other than `409`).
    CommitFailed,
    Commits(CommitsAfter),
    /// The commits could not be fetched.
    FetchFailed,
    /// The event socket came back: frames may have been missed.
    Resync,
    /// The deadline of the last [`Effect::Wake`] passed.
    Wake,
    /// Join the group again with a new key package (after [`Effect::Failed`], or a person's
    /// Retry).
    Retry,
    /// The device left the call.
    Leave,
}

/// Why the engine stopped trying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No group or key package could be made.
    CreateFailed,
    /// A Welcome that does not open for this call, group and server: its key package is
    /// spent. [`Input::Retry`] sends another.
    WelcomeRefused,
    /// Joining again was needed more often than the server allows; the group state is kept
    /// as it was.
    TooManyRejoins,
}

/// What the driver does.
#[derive(Debug)]
pub enum Effect {
    /// `POST /e2ee/group`; answer with [`Input::GroupClaimed`].
    ClaimGroup {
        group_id: Vec<u8>,
    },
    /// `POST /e2ee/key-packages`.
    SendKeyPackage(Vec<u8>),
    /// `POST /e2ee/commits`; answer with [`Input::CommitAnswer`] or [`Input::CommitFailed`].
    PostCommit(OutgoingCommit),
    /// `GET /e2ee/commits?after=`; answer with [`Input::Commits`] or [`Input::FetchFailed`].
    FetchCommits {
        after: u64,
    },
    /// The SFrame keys of the epoch this device just entered: install them.
    Keys(Box<EpochKeys>),
    /// The leaves with no roster entry now, shown with a warning (7.2). Sent when the set
    /// changes, empty when it clears.
    UnknownDevices(Vec<RosterLeaf>),
    /// This device's leaf was removed: it gets no keys again; clear the frame keys.
    Removed,
    Failed(Failure),
    /// Arm the one timer for this deadline (replacing any other), or cancel it.
    Wake(Option<Duration>),
}

/// Where the engine is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Not started.
    Idle,
    /// Waiting for the answer to the group claim.
    Claiming,
    /// A key package is out; waiting for the Welcome.
    Joining,
    /// In the group.
    Active,
    /// Gave up until [`Input::Retry`].
    Failed,
    /// Removed from the group: no keys again.
    Removed,
    /// [`Input::Leave`] came.
    Left,
}

/// A key package waiting to be added.
struct PendingKp {
    user: String,
    device: String,
    identity: Identity,
    key: Vec<u8>,
    bytes: Vec<u8>,
    vouched: Option<Vec<u8>>,
    since: Duration,
}

/// A leaf of the group as the roster check sees it.
struct Seen {
    identity: Identity,
    key: Vec<u8>,
    /// Has it been on the roster since it was added?
    matched: bool,
    /// Since when it is not (a device that left, or one never known).
    unmatched_since: Option<Duration>,
}

/// A device's call state.
pub struct MemberState {
    device: DeviceKey,
    identity: Identity,
    context: CallContext,
    group_id: Vec<u8>,
    claim_group: bool,
    rekey_every: Option<Duration>,
    phase: Phase,
    group: Option<Box<CallGroup>>,
    join: Option<PendingJoin>,
    roster: Option<Vec<RosterDevice>>,
    pending: Vec<PendingKp>,
    seen: BTreeMap<u32, Seen>,
    reported: Vec<(u32, Vec<u8>)>,
    /// Commits that came before the Welcome, as `(epoch, bytes)`.
    buffered: VecDeque<(u64, Vec<u8>)>,
    /// Times the key packages went out within [`REJOIN_WINDOW`].
    key_packages: VecDeque<Duration>,
    fetching: bool,
    refetch: bool,
    /// Devices a staged commit is adding, while its answer is awaited.
    inflight: Option<Vec<String>>,
    next_rekey: Option<Duration>,
    /// No commit before this (a refused commit is retried after the failover time).
    blocked_until: Option<Duration>,
    armed: Option<Duration>,
}

impl MemberState {
    /// A device that has not started; send [`Input::Begin`].
    pub fn new(cfg: Config) -> Result<Self, IdentityError> {
        let identity = Identity::member(&cfg.user_id, &cfg.device_id)?;
        Ok(MemberState {
            device: cfg.device,
            identity,
            context: cfg.context,
            group_id: cfg.group_id,
            claim_group: cfg.claim_group,
            rekey_every: cfg.rekey_every,
            phase: Phase::Idle,
            group: None,
            join: None,
            roster: None,
            pending: Vec::new(),
            seen: BTreeMap::new(),
            reported: Vec::new(),
            buffered: VecDeque::new(),
            key_packages: VecDeque::new(),
            fetching: false,
            refetch: false,
            inflight: None,
            next_rekey: None,
            blocked_until: None,
            armed: None,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The current epoch, while in the group.
    pub fn epoch(&self) -> Option<u64> {
        self.group.as_ref().map(|g| g.epoch())
    }

    /// The safety code of the current epoch (design doc 7.4), while in the group.
    pub fn safety_code(&self) -> Option<SafetyCode> {
        self.group
            .as_ref()
            .filter(|g| g.is_active())
            .map(|g| g.safety_code())
    }

    /// The group's leaves, while in it.
    pub fn leaves(&self) -> Vec<RosterLeaf> {
        self.group.as_ref().map(|g| g.roster()).unwrap_or_default()
    }

    /// The number of devices in the group.
    pub fn members(&self) -> usize {
        self.group.as_ref().map_or(0, |g| g.member_count())
    }

    /// This device's identity.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }
}

impl std::fmt::Debug for MemberState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemberState")
            .field("identity", &self.identity)
            .field("phase", &self.phase)
            .field("epoch", &self.epoch())
            .finish_non_exhaustive()
    }
}

/// One step: what happened at `now`, and what to do about it.
pub fn step(s: &mut MemberState, now: Duration, input: Input) -> Vec<Effect> {
    let mut fx = Vec::new();
    match input {
        Input::Leave => leave(s),
        Input::Retry => {
            if matches!(s.phase, Phase::Joining | Phase::Active | Phase::Failed) {
                start_join(s, now, &mut fx);
            }
        }
        Input::Begin => {
            if s.phase == Phase::Idle {
                if s.claim_group {
                    s.phase = Phase::Claiming;
                    fx.push(Effect::ClaimGroup {
                        group_id: s.group_id.clone(),
                    });
                } else {
                    start_join(s, now, &mut fx);
                }
            }
        }
        Input::GroupClaimed(claim) => {
            if s.phase == Phase::Claiming {
                match claim {
                    GroupClaim::Taken { .. } => start_join(s, now, &mut fx),
                    GroupClaim::Created => {
                        match CallGroup::create(
                            &s.device,
                            s.identity.clone(),
                            &s.group_id,
                            &s.context,
                        ) {
                            Ok(g) => {
                                s.group = Some(Box::new(g));
                                s.phase = Phase::Active;
                                s.next_rekey = s.rekey_every.map(|d| now + d);
                                entered(s, now, &mut fx);
                            }
                            Err(_) => {
                                s.phase = Phase::Failed;
                                fx.push(Effect::Failed(Failure::CreateFailed));
                            }
                        }
                    }
                }
            }
        }
        Input::Roster(devices) => {
            s.roster = Some(devices);
            if s.phase == Phase::Active {
                refresh_seen(s, now);
                report_unknown(s, &mut fx);
            }
        }
        Input::KeyPackage {
            user,
            device,
            key_package,
            identity_key,
        } => key_package_in(s, now, user, device, key_package, identity_key),
        Input::Commit { epoch, commit } => match s.phase {
            Phase::Joining => {
                if s.buffered.len() == MAX_BUFFERED {
                    s.buffered.pop_front();
                }
                s.buffered.push_back((epoch, commit));
            }
            Phase::Active => {
                // A commit for the epoch this device is committing in won the race.
                if s.inflight.is_some() && s.epoch() == Some(epoch) {
                    drop_staged(s);
                }
                apply_commit(s, now, epoch, &commit, false, &mut fx);
            }
            _ => {}
        },
        Input::Welcome { welcome, .. } => welcome_in(s, now, &welcome, &mut fx),
        Input::CommitAnswer(answer) => {
            if s.phase == Phase::Active
                && let Some(added) = s.inflight.take()
            {
                match answer {
                    CommitAnswer::Accepted => accepted(s, now, added, &mut fx),
                    CommitAnswer::Moved { epoch } => {
                        discard_staged(s);
                        if s.epoch().is_some_and(|e| e < epoch) {
                            request_fetch(s, &mut fx);
                        } else {
                            s.blocked_until = Some(now + FAILOVER);
                        }
                    }
                }
            }
        }
        Input::CommitFailed => {
            if s.inflight.take().is_some() {
                discard_staged(s);
                s.blocked_until = Some(now + FAILOVER);
            }
        }
        Input::Commits(page) => {
            s.fetching = false;
            if s.phase == Phase::Active {
                match page {
                    CommitsAfter::Gone => auto_rejoin(s, now, &mut fx),
                    CommitsAfter::Commits(list) => {
                        for (epoch, bytes) in list {
                            if s.phase != Phase::Active {
                                break;
                            }
                            apply_commit(s, now, epoch, &bytes, true, &mut fx);
                        }
                    }
                }
            }
        }
        Input::FetchFailed => {
            if s.fetching {
                s.fetching = false;
                s.refetch = true;
                s.blocked_until = Some(now + FAILOVER);
            }
        }
        Input::Resync => match s.phase {
            Phase::Active => request_fetch(s, &mut fx),
            Phase::Joining => auto_rejoin(s, now, &mut fx),
            _ => {}
        },
        Input::Wake => s.armed = None,
    }
    settle(s, now, &mut fx);
    fx
}

fn leave(s: &mut MemberState) {
    s.phase = Phase::Left;
    s.group = None;
    s.join = None;
    s.pending.clear();
    s.buffered.clear();
    s.inflight = None;
}

/// A fresh key package of this device's key: `Joining`, whatever it was in before.
fn start_join(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    match PendingJoin::new(&s.device, s.identity.clone()) {
        Ok((pending, kp)) => {
            s.join = Some(pending);
            s.group = None;
            s.phase = Phase::Joining;
            s.buffered.clear();
            s.inflight = None;
            s.fetching = false;
            s.refetch = false;
            s.seen.clear();
            s.reported.clear();
            s.key_packages.push_back(now);
            fx.push(Effect::SendKeyPackage(kp));
        }
        Err(_) => {
            s.phase = Phase::Failed;
            fx.push(Effect::Failed(Failure::CreateFailed));
        }
    }
}

/// Joins again by itself, if the server's rate allows it.
fn auto_rejoin(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    while s
        .key_packages
        .front()
        .is_some_and(|t| now.saturating_sub(*t) >= REJOIN_WINDOW)
    {
        s.key_packages.pop_front();
    }
    if s.key_packages.len() > AUTO_REJOINS {
        fx.push(Effect::Failed(Failure::TooManyRejoins));
        return;
    }
    start_join(s, now, fx);
}

fn welcome_in(s: &mut MemberState, now: Duration, welcome: &[u8], fx: &mut Vec<Effect>) {
    if s.phase != Phase::Joining {
        return;
    }
    let Some(pending) = s.join.take() else {
        return;
    };
    match pending.join(welcome, &s.group_id, &s.context) {
        Ok(group) => {
            s.group = Some(Box::new(group));
            s.phase = Phase::Active;
            s.key_packages.clear();
            s.next_rekey = s.rekey_every.map(|d| now + d);
            entered(s, now, fx);
            let mut buffered: Vec<_> = s.buffered.drain(..).collect();
            buffered.sort_by_key(|(e, _)| *e);
            for (epoch, bytes) in buffered {
                if s.phase != Phase::Active {
                    break;
                }
                apply_commit(s, now, epoch, &bytes, false, fx);
            }
        }
        Err(_) => {
            s.phase = Phase::Failed;
            fx.push(Effect::Failed(Failure::WelcomeRefused));
        }
    }
}

/// Applies a commit by another device. One made before this epoch is ignored; one made after
/// is a gap: fetched, or (when it came from a fetch) a reason to join again.
fn apply_commit(
    s: &mut MemberState,
    now: Duration,
    epoch: u64,
    bytes: &[u8],
    from_fetch: bool,
    fx: &mut Vec<Effect>,
) {
    let Some(group) = s.group.as_mut() else {
        return;
    };
    let current = group.epoch();
    if epoch < current {
        return;
    }
    if epoch > current {
        if from_fetch {
            auto_rejoin(s, now, fx);
        } else {
            request_fetch(s, fx);
        }
        return;
    }
    match group.process_commit(bytes) {
        Ok(outcome) if outcome.removed_self => removed(s, fx),
        Ok(_) => entered(s, now, fx),
        Err(_) => auto_rejoin(s, now, fx),
    }
}

fn request_fetch(s: &mut MemberState, fx: &mut Vec<Effect>) {
    if s.fetching {
        return;
    }
    if let Some(epoch) = s.epoch() {
        s.fetching = true;
        s.refetch = false;
        fx.push(Effect::FetchCommits { after: epoch });
    }
}

fn removed(s: &mut MemberState, fx: &mut Vec<Effect>) {
    s.phase = Phase::Removed;
    s.group = None;
    s.join = None;
    s.pending.clear();
    s.buffered.clear();
    s.inflight = None;
    s.fetching = false;
    fx.push(Effect::Removed);
}

/// The staged commit lost: dropped, the group stays in its epoch.
fn discard_staged(s: &mut MemberState) {
    if let Some(g) = s.group.as_mut() {
        let _ = g.discard_commit();
    }
}

fn drop_staged(s: &mut MemberState) {
    s.inflight = None;
    discard_staged(s);
}

/// The staged commit was accepted: its epoch is this device's now.
fn accepted(s: &mut MemberState, now: Duration, added: Vec<String>, fx: &mut Vec<Effect>) {
    let Some(g) = s.group.as_mut() else {
        return;
    };
    if g.confirm_commit().is_err() {
        auto_rejoin(s, now, fx);
        return;
    }
    s.pending.retain(|p| !added.contains(&p.device));
    s.next_rekey = s.rekey_every.map(|d| now + d);
    entered(s, now, fx);
}

/// The group entered a new epoch: its keys, the roster check, the key packages it used.
fn entered(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    let Some(group) = s.group.as_ref() else {
        return;
    };
    if let Ok(keys) = group.epoch_keys() {
        fx.push(Effect::Keys(Box::new(keys)));
    }
    let group = s.group.as_ref().expect("checked above");
    s.pending
        .retain(|p| !group.contains_key_package(&p.bytes).unwrap_or(false));
    s.fetching = false;
    refresh_seen(s, now);
    report_unknown(s, fx);
}

/// A device on the roster as an MLS identity.
fn roster_identity(d: &RosterDevice) -> Option<Identity> {
    match d.device.strip_prefix("guest:") {
        Some(guest) => Identity::guest(guest).ok(),
        None => Identity::member(&d.user, &d.device).ok(),
    }
}

fn roster_entries(s: &MemberState) -> Vec<RosterEntry> {
    s.roster
        .iter()
        .flatten()
        .filter_map(|d| {
            Some(RosterEntry {
                identity: roster_identity(d)?,
                identity_key: d.identity_key.clone()?,
            })
        })
        .collect()
}

/// Compares the group's leaves with the roster, remembering since when a leaf has none.
fn refresh_seen(s: &mut MemberState, now: Duration) {
    if s.roster.is_none() {
        return;
    }
    let Some(group) = s.group.as_ref() else {
        return;
    };
    let entries = roster_entries(s);
    let own = group.own_leaf();
    let mut seen = BTreeMap::new();
    for l in group.roster().into_iter().filter(|l| l.leaf != own) {
        let on = entries
            .iter()
            .any(|e| e.identity == l.identity && e.identity_key == l.signature_key);
        let mut e = s
            .seen
            .remove(&l.leaf)
            .filter(|e| e.identity == l.identity && e.key == l.signature_key)
            .unwrap_or(Seen {
                identity: l.identity.clone(),
                key: l.signature_key.clone(),
                matched: false,
                unmatched_since: None,
            });
        if on {
            e.matched = true;
            e.unmatched_since = None;
        } else if e.unmatched_since.is_none() {
            e.unmatched_since = Some(now);
        }
        seen.insert(l.leaf, e);
    }
    s.seen = seen;
}

fn report_unknown(s: &mut MemberState, fx: &mut Vec<Effect>) {
    let Some(group) = s.group.as_ref() else {
        return;
    };
    let unknown: Vec<RosterLeaf> = group
        .roster()
        .into_iter()
        .filter(|l| {
            s.seen
                .get(&l.leaf)
                .is_some_and(|e| e.unmatched_since.is_some())
        })
        .collect();
    let key: Vec<(u32, Vec<u8>)> = unknown
        .iter()
        .map(|l| (l.leaf, l.signature_key.clone()))
        .collect();
    if key != s.reported {
        s.reported = key;
        fx.push(Effect::UnknownDevices(unknown));
    }
}

fn key_package_in(
    s: &mut MemberState,
    now: Duration,
    user: String,
    device: String,
    key_package: Vec<u8>,
    vouched: Option<Vec<u8>>,
) {
    let Some(group) = s.group.as_ref() else {
        return;
    };
    let Ok((identity, key)) = CallGroup::validate_key_package(&key_package) else {
        return;
    };
    let named = match device.strip_prefix("guest:") {
        Some(guest) => Identity::guest(guest),
        None => Identity::member(&user, &device),
    };
    if named.ok().as_ref() != Some(&identity) || identity == s.identity {
        return;
    }
    if group.contains_key_package(&key_package).unwrap_or(true) {
        return;
    }
    s.pending.retain(|p| p.device != device);
    if s.pending.len() >= MAX_PENDING {
        s.pending.remove(0);
    }
    s.pending.push(PendingKp {
        user,
        device,
        identity,
        key,
        bytes: key_package,
        vouched,
        since: now,
    });
}

/// Is this key package's key the one the roster (or the server, off the roster) names?
fn authorised(s: &MemberState, p: &PendingKp) -> bool {
    let Some(roster) = &s.roster else {
        return false;
    };
    match roster
        .iter()
        .find(|d| d.device == p.device && d.user == p.user)
    {
        Some(d) => d.identity_key.as_deref() == Some(p.key.as_slice()),
        None => p.vouched.as_deref() == Some(p.key.as_slice()),
    }
}

/// What the committer would do now.
struct Work {
    /// Leaves to remove, with the time each is due.
    removes: Vec<(u32, Duration)>,
    /// Indices into `pending` to add, with the time each is due.
    adds: Vec<(usize, Duration)>,
}

fn work(s: &MemberState) -> Work {
    let mut w = Work {
        removes: Vec::new(),
        adds: Vec::new(),
    };
    let Some(group) = s.group.as_ref() else {
        return w;
    };
    if s.roster.is_none() {
        return w;
    }
    for (leaf, e) in &s.seen {
        if let Some(since) = e.unmatched_since {
            let grace = if e.matched {
                Duration::ZERO
            } else {
                UNKNOWN_DEVICE_GRACE
            };
            w.removes.push((*leaf, since + grace));
        }
    }
    let leaves = group.roster();
    let own = group.own_leaf();
    for (i, p) in s.pending.iter().enumerate() {
        if !authorised(s, p) {
            continue;
        }
        let due = p.since + BATCH_WAIT;
        w.adds.push((i, due));
        // A device that joined again replaces its old leaf in the same commit.
        for l in leaves
            .iter()
            .filter(|l| l.identity == p.identity && l.leaf != own)
        {
            if !w.removes.iter().any(|(leaf, _)| *leaf == l.leaf) {
                w.removes.push((l.leaf, due));
            }
        }
    }
    w
}

/// After every step: commit what this device is the one to commit, and arm the one deadline.
fn settle(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    let mut wake: Option<Duration> = None;
    if s.phase == Phase::Active && s.inflight.is_none() && !s.fetching {
        s.pending
            .retain(|p| now.saturating_sub(p.since) < PENDING_TTL);
        if let Some(b) = s.blocked_until {
            if now >= b {
                s.blocked_until = None;
            } else {
                wake = min_of(wake, b);
            }
        }
        if s.blocked_until.is_none() && s.refetch {
            request_fetch(s, fx);
        }
        if s.blocked_until.is_none() && !s.fetching {
            for _ in 0..3 {
                match committer_turn(s, now) {
                    Turn::Now => {
                        if commit(s, now, fx) {
                            break;
                        }
                    }
                    Turn::At(t) => {
                        wake = min_of(wake, t);
                        break;
                    }
                    Turn::Never => break,
                }
            }
            if s.inflight.is_none()
                && !s.fetching
                && let Some(due) = s.next_rekey
            {
                if now >= due {
                    rekey(s, now, fx);
                } else {
                    wake = min_of(wake, due);
                }
            }
        }
    }
    if s.inflight.is_some() || s.fetching || s.phase != Phase::Active {
        wake = None;
    }
    if wake != s.armed {
        s.armed = wake;
        fx.push(Effect::Wake(wake));
    }
}

fn min_of(a: Option<Duration>, b: Duration) -> Option<Duration> {
    Some(a.map_or(b, |a| a.min(b)))
}

enum Turn {
    /// Nothing for this device to commit.
    Never,
    /// Commit now.
    Now,
    /// This device's turn comes at this time.
    At(Duration),
}

/// Whether the work pending is this device's to commit: the first in order for the batch
/// wait, then each next one after every failover time (design doc 5.3).
fn committer_turn(s: &MemberState, now: Duration) -> Turn {
    let Some(group) = s.group.as_ref() else {
        return Turn::Never;
    };
    let w = work(s);
    let Some(base) = w
        .removes
        .iter()
        .map(|(_, t)| *t)
        .chain(w.adds.iter().map(|(_, t)| *t))
        .min()
    else {
        return Turn::Never;
    };
    let roster_ids: Vec<Identity> = s
        .roster
        .iter()
        .flatten()
        .filter_map(roster_identity)
        .collect();
    let order = committer::order(&committer::leaves(&group.roster()), &roster_ids);
    let Some(me) = order.iter().position(|l| *l == group.own_leaf()) else {
        return Turn::Never;
    };
    let n = order.len();
    let first = if now < base {
        0
    } else {
        ((now - base).as_millis() / FAILOVER.as_millis()) as usize
    };
    let k = (first..first + n)
        .find(|k| k % n == me)
        .expect("a full round contains every position");
    let due = base + FAILOVER * k as u32;
    if due <= now { Turn::Now } else { Turn::At(due) }
}

/// Stages and posts the commit of everything due. False when nothing could be staged (the
/// key packages that would not stage are dropped, or the commit is retried later).
fn commit(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) -> bool {
    let w = work(s);
    let adds: Vec<usize> = w
        .adds
        .iter()
        .filter(|(_, t)| *t <= now)
        .map(|(i, _)| *i)
        .take(MAX_ADDS_PER_COMMIT)
        .collect();
    let mut removes: Vec<u32> = w
        .removes
        .iter()
        .filter(|(leaf, t)| {
            *t <= now
                // A replaced leaf only goes with the add that replaces it.
                && (s.seen.get(leaf).is_some_and(|e| e.unmatched_since.is_some())
                    || adds.iter().any(|i| {
                        s.group.as_ref().is_some_and(|g| {
                            g.roster().iter().any(|l| {
                                l.leaf == *leaf && l.identity == s.pending[*i].identity
                            })
                        })
                    }))
        })
        .map(|(leaf, _)| *leaf)
        .collect();
    removes.sort_unstable();
    removes.dedup();
    if adds.is_empty() && removes.is_empty() {
        return false;
    }
    let bytes: Vec<Vec<u8>> = adds.iter().map(|i| s.pending[*i].bytes.clone()).collect();
    let devices: Vec<String> = adds.iter().map(|i| s.pending[*i].device.clone()).collect();
    let Some(group) = s.group.as_mut() else {
        return false;
    };
    match group.commit_changes(&removes, &bytes) {
        Ok(c) => {
            s.inflight = Some(devices.clone());
            fx.push(Effect::PostCommit(OutgoingCommit {
                epoch: c.epoch,
                commit: c.commit,
                welcome: c.welcome,
                welcome_to: devices,
            }));
            true
        }
        Err(_) if !adds.is_empty() => {
            // Packages that cannot be added never will be: drop them, commit the rest.
            let mut i = 0;
            s.pending.retain(|_| {
                let drop = adds.contains(&i);
                i += 1;
                !drop
            });
            false
        }
        Err(_) => {
            s.blocked_until = Some(now + FAILOVER);
            true
        }
    }
}

/// The hourly re-key of this device's own leaf.
fn rekey(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    s.next_rekey = s.rekey_every.map(|d| now + d);
    let Some(group) = s.group.as_mut() else {
        return;
    };
    if let Ok(c) = group.commit_update() {
        s.inflight = Some(Vec::new());
        fx.push(Effect::PostCommit(OutgoingCommit {
            epoch: c.epoch,
            commit: c.commit,
            welcome: None,
            welcome_to: Vec::new(),
        }));
    }
}
