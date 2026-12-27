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
//! - installs every [`Effect::Keys`] in its frame keys, and drops them on
//!   [`Effect::ClearKeys`]. That effect comes whenever the device holds keys and its phase is
//!   no longer [`Phase::Active`]: on `Rejoining`, `Removed`, `Failed` and `Left`, and while a
//!   removed device waits in `Joining` for a Welcome. `Rejoining`, `Removed` and `Failed`
//!   carry no keys themselves: only `ClearKeys` does, and no key-bearing effect stays valid
//!   after it. Use a reset that a later epoch can install again (`FrameKeys::reset`), not
//!   the terminal `FrameKeys::clear`, until the call is over;
//! - on [`Effect::NewGroup`] (the call's group was replaced, see "Resetting" below) restarts
//!   the frame keys (`FrameKeys::restart`): the new group's epochs begin again at 0;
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
//!   (`410`) or do not apply, as the server's key package bucket allows (five, then one every
//!   twelve seconds, one kept for a person's Retry).
//! - **Committing** (5.3): the committer is the lowest leaf of a member device still on the
//!   roster. It waits 200 ms after the first pending key package to batch joins, removes a
//!   device that left at once, removes a leaf of no roster entry after 5 seconds (7.2) and
//!   replaces the old leaf of a device that joined again, all in one commit. If a pending
//!   change is not committed within 3 seconds the next device in leaf order commits it, and
//!   so on round the order. A commit that loses the epoch race is dropped and the winner's
//!   applied. Each device re-keys its own leaf every hour.
//! - **Failing**: every request has an exit. A failed request is retried with a doubling
//!   wait (3 s to a minute, or the server's `retry_after_s`); a refusal for good ends in
//!   [`Effect::Failed`]; a claim or join with no answer ends after [`JOIN_TIMEOUT`]; a
//!   commit that was posted stays staged until the answer or the fetch after a `409`
//!   shows whether the server took it. Key packages follow the server's bucket (burst
//!   five, one more every twelve seconds, kept per device across joins).
//! - **Resetting**: a commit the server took but no device can apply (made in an epoch the
//!   server is now past) leaves every device rejoining with a key package and nobody in the
//!   group to Welcome them. A device still in Joining with no Welcome [`RESET_AFTER`] after
//!   its join began claims a fresh random group id that `replaces` the current one, once per
//!   join ([`Effect::ClaimGroup`] with `replaces`). The server lets it only when the group is
//!   orphaned (every roster device but the last commit's author has a key package waiting);
//!   else it answers `409` ([`GroupClaim::Taken`], which drops the key packages kept for the
//!   claim) and the device simply goes on waiting until [`JOIN_TIMEOUT`]; a transient failure
//!   posts the same claim again with the back-off. A commits page that names another group
//!   than the device holds is a reset as well (it missed the frame). On success ([`GroupClaim::Created`]) the device is alone in epoch 0 of
//!   the new group, the server hands it the waiting key packages (kept even if they arrive
//!   before the answer) and it Welcomes everyone. The others hear [`Input::GroupReset`]: a
//!   device waiting for a Welcome keeps its key package (the server hands it over) and its
//!   clock starts again, a device in the old group joins the new one, a failed or removed one
//!   only takes the new id (so a Retry works). The claim rides the engine's one deadline.
//! - **Webinars** (protocol section 9.5.5, [`Config::webinar`]): the roster is the stage, so
//!   the stage keeps the leaves of the audience by the attendee list. A leaf neither names is
//!   removed [`AUDIENCE_GRACE`] after a list asked for since then arrived without it; until
//!   one did, nobody is removed on a guess. An attendee is a passive member: it is handed no
//!   sending key and never commits, re-keys or resets. A promoted one re-keys its leaf at
//!   once, so the keys it sends with are of a fresh epoch and no counter ever restarts.
//! - **Checking** (7.2): a key package is added only if its key is the roster entry's
//!   (or, for a device not on the roster, the key the server vouched for).
//!
//! The only deadline the engine ever asks for is the next moment one of those rules applies;
//! with nothing pending that is the hourly re-key.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use call_crypto::committer::{self, FAILOVER, UNKNOWN_DEVICE_GRACE};
use call_crypto::{
    CallContext, CallGroup, DeviceKey, EpochKeys, Identity, IdentityError, PendingJoin,
    RosterEntry, RosterLeaf, SafetyCode, Stream,
};

pub use call_crypto::committer::BATCH_WAIT;

/// Key packages one commit adds at most.
pub const MAX_ADDS_PER_COMMIT: usize = 50;
/// How often a device re-keys its own leaf (design doc 5.3).
pub const REKEY_INTERVAL: Duration = Duration::from_secs(3600);
/// How long a join or a group claim may wait for its answer before the engine gives up
/// (the guest side waits as long for its first keys).
pub const JOIN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a device waits for its Welcome before it sends a fresh key package.
pub const JOIN_RESEND: Duration = Duration::from_secs(10);
/// How long a device waits in Joining, with no Welcome, before it claims a fresh group that
/// replaces the call's (once per join): the server lets it only when the group is orphaned.
/// The server enforces its own ten seconds (a quiet group, a package that waited); this is a
/// margin over them.
pub const RESET_AFTER: Duration = Duration::from_secs(12);
/// Key packages out at once, each of which a Welcome may name.
pub const MAX_JOINS: usize = 4;
/// Welcomes naming a key package that do not open, taken within one join.
pub const MAX_BAD_WELCOMES: u32 = 3;
/// Pages of old commits taken, while the server says the group is ahead, before the device
/// joins again.
const MAX_STALE_PAGES: u32 = 3;
/// Key packages sent again within one join, after the first.
const MAX_RESENDS: u32 = 2;
/// The wait after a failed request, doubling up to the cap.
const BACKOFF_BASE: Duration = Duration::from_secs(3);
const BACKOFF_CAP: Duration = Duration::from_secs(60);

/// Commits kept while waiting for a Welcome (the server keeps sixteen).
pub const MAX_BUFFERED: usize = 16;
/// How long after the attendee list stopped naming somebody their leaf is removed.
pub const AUDIENCE_GRACE: Duration = Duration::from_millis(500);
/// How long the stage waits for `call_audience` to announce an attendee it was asked to add
/// before it asks for the list itself.
const VOUCH_CHECK: Duration = Duration::from_secs(2);
/// Key packages kept waiting to be added, and for how long (the server drops them at 60 s).
pub const MAX_PENDING: usize = 256;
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
    /// This device's seat in a webinar, `None` in a meeting. In a webinar the roster is the
    /// stage only: a key package of a device that is not on it is added when the server
    /// vouches for its key (an attendee, design doc 7.2), and refused in a meeting.
    pub webinar: Option<Seat>,
}

/// Where a device sits in a webinar (protocol section 9.5.5). It follows the person's role
/// ([`Input::Seat`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    /// A host or panelist: sends, commits, and keeps the audience's leaves.
    Stage,
    /// An attendee: a passive member. It follows the commits and opens frames, is handed no
    /// sending key, and never commits, re-keys or resets the group.
    Audience,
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
    /// A page that names the group's current id: when it is not the one this device knows,
    /// the group was reset and the device missed [`Input::GroupReset`].
    Page {
        group_id: Vec<u8>,
        commits: Vec<(u64, Vec<u8>)>,
    },
    /// `410`: older than the server keeps.
    Gone,
}

/// Why a request did not get an answer the engine can use, as the driver (or
/// [`crate::wire`]) classifies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestFailure {
    /// No answer, a dropped connection, `5xx`: try again after a back-off.
    Transient,
    /// `429`: try again after `retry_after`.
    RateLimited { retry_after: Duration },
    /// `400`, `403`, `404`, `409` without an epoch (no group), `413`, `422`: asking again
    /// will not help.
    Permanent,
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
    /// The commit could not be posted (no answer, or an error other than `409` with an
    /// epoch), and why.
    CommitFailed(RequestFailure),
    Commits(CommitsAfter),
    /// The commits could not be fetched, and why.
    FetchFailed(RequestFailure),
    /// The key package could not be posted, and why.
    KeyPackageFailed(RequestFailure),
    /// The group could not be claimed (an error other than `409` with an epoch), and why.
    ClaimFailed(RequestFailure),
    /// The event socket came back: frames may have been missed.
    Resync,
    /// The deadline of the last [`Effect::Wake`] passed.
    Wake,
    /// Join the group again with a new key package (after [`Effect::Failed`], or a person's
    /// Retry).
    Retry,
    /// The device left the call.
    Leave,
    /// The person's role changed in a webinar.
    Seat(Seat),
    /// The audience of the webinar changed (`call_audience`): the stage asks for it again.
    AudienceChanged,
    /// The answer to [`Effect::FetchAudience`]: every attendee's user id (`guest:<id>` for a
    /// guest).
    Audience(Vec<String>),
    /// The audience could not be fetched, and why.
    AudienceFailed(RequestFailure),
    /// `call_e2ee_group`: another device replaced the call's orphaned group with a new one.
    GroupReset {
        group_id: Vec<u8>,
    },
}

/// Why the engine stopped trying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No group or key package could be made.
    CreateFailed,
    /// A Welcome that names the last key package this device has out but does not open for
    /// this call, group and server: that key package is spent. [`Input::Retry`] sends
    /// another. A Welcome that names none of the key packages is not for this device (or
    /// is stale) and is ignored.
    WelcomeRefused,
    /// Joining again was needed more often than the server allows (or [`Input::Retry`] came
    /// with no key package left in the budget); the group state is kept as it was.
    TooManyRejoins {
        /// When the key package budget has one for [`Input::Retry`] (the engine's clock).
        retry_at: Duration,
    },
    /// No Welcome (or group claim answer) within [`JOIN_TIMEOUT`]. [`Input::Retry`] tries
    /// again.
    JoinTimedOut,
    /// The server refused a request for good (not a member, no group, too large).
    Rejected,
}

/// What the driver does.
#[derive(Debug)]
pub enum Effect {
    /// `POST /e2ee/group`; answer with [`Input::GroupClaimed`]. With `replaces` it is a
    /// reset claim: a fresh `group_id` for the call's group, which the server lets only
    /// when that group is orphaned (nobody left in it can Welcome a device).
    ClaimGroup {
        group_id: Vec<u8>,
        replaces: Option<Vec<u8>>,
    },
    /// The call's group was replaced by a new one (a reset): its epochs begin again at 0,
    /// so drop what the frame keys remember of the old group's epochs
    /// (`FrameKeys::restart`). Comes after any [`Effect::ClearKeys`] of the same step and
    /// before the first [`Effect::Keys`] of the new group.
    NewGroup,
    /// `POST /e2ee/key-packages`.
    SendKeyPackage(Vec<u8>),
    /// `POST /e2ee/commits`; answer with [`Input::CommitAnswer`] or [`Input::CommitFailed`].
    PostCommit(OutgoingCommit),
    /// `GET /e2ee/commits?after=`; answer with [`Input::Commits`] or [`Input::FetchFailed`].
    FetchCommits {
        after: u64,
    },
    /// `GET /calls/{id}/attendees`, every page; answer with [`Input::Audience`] or
    /// [`Input::AudienceFailed`].
    FetchAudience,
    /// This device moved to the audience: drop the sending keys of the current epoch
    /// (`FrameKeys::stop_sending`). The next epoch's keys carry none while it sits there.
    StopSending,
    /// The SFrame keys of the epoch this device just entered: install them.
    Keys(Box<EpochKeys>),
    /// The leaves with no roster entry now, shown with a warning (7.2). Sent when the set
    /// changes, empty when it clears.
    UnknownDevices(Vec<UnknownLeaf>),
    /// This device is joining the group again with a new key package: show it. Its frame
    /// keys are dropped by the [`Effect::ClearKeys`] of the same step.
    Rejoining,
    /// A roster device's call identity key is not the one it had: its leaf is replaced
    /// and the person should be warned (design doc 7.1).
    DeviceKeyChanged {
        user: String,
        device: String,
    },
    /// Every [`Effect::Keys`] before this one is no longer valid: drop the frame keys (a reset
    /// that a newer epoch installs over, not a terminal clear). Sent once each time the
    /// device leaves [`Phase::Active`] while holding keys.
    ClearKeys,
    /// This device's leaf was removed and no Welcome is coming: it gets no keys unless it
    /// joins again ([`Input::Retry`]). The step also carries [`Effect::ClearKeys`].
    Removed,
    Failed(Failure),
    /// Arm the one timer for this deadline (replacing any other), or cancel it.
    Wake(Option<Duration>),
}

/// A leaf of the group no roster entry matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownLeaf {
    pub leaf: u32,
    /// `None` when the credential is not a Parla identity at all.
    pub identity: Option<Identity>,
    pub signature_key: Vec<u8>,
}

/// Why [`MemberState::new`] refused.
#[derive(Debug)]
pub enum ConfigError {
    Identity(IdentityError),
    /// `rekey_every` was `Some(Duration::ZERO)`: it would re-key in a loop.
    ZeroRekey,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Identity(e) => write!(f, "{e}"),
            ConfigError::ZeroRekey => write!(f, "rekey_every must not be zero"),
        }
    }
}

impl std::error::Error for ConfigError {}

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
    /// `None` when the credential is not a Parla identity.
    identity: Option<Identity>,
    key: Vec<u8>,
    /// Has it been on the roster since it was added?
    matched: bool,
    /// Since when it is not (a device that left, or one never known).
    unmatched_since: Option<Duration>,
    /// Has the person been told its roster key changed?
    key_warned: bool,
    /// In a webinar: a Parla identity the roster does not list, so the attendee list decides.
    audience: bool,
    /// The step it became unmatched in: only a list asked for in that step or later counts.
    unmatched_step: u64,
    /// When such a list arrived without it.
    confirmed: Option<Duration>,
}

impl Seen {
    /// When the leaf is due to be removed; `None` while it stays.
    fn remove_at(&self) -> Option<Duration> {
        let since = self.unmatched_since?;
        if self.audience {
            return Some(self.confirmed?.saturating_add(AUDIENCE_GRACE));
        }
        let grace = if self.matched {
            Duration::ZERO
        } else {
            UNKNOWN_DEVICE_GRACE
        };
        Some(since.saturating_add(grace))
    }

    /// Unmatched, and no attendee list has said so yet.
    fn unconfirmed(&self) -> bool {
        self.audience && self.unmatched_since.is_some() && self.confirmed.is_none()
    }
}

/// What the stage knows of a webinar's audience.
#[derive(Default)]
struct Audience {
    /// The user ids the last list named.
    listed: BTreeSet<Vec<u8>>,
    /// Users whose key package the server vouched for, with the step and the time, until a
    /// list asked for after that arrives.
    vouched: BTreeMap<Vec<u8>, (u64, Duration)>,
    /// A list is on its way, asked for in `asked_step`.
    asking: bool,
    asked_step: u64,
    /// The audience changed since the last list was asked for.
    changed: bool,
    /// Consecutive failures, and when to ask again.
    fails: u32,
    retry_at: Option<Duration>,
}

impl Audience {
    fn names(&self, id: &Identity) -> bool {
        let user = id.media_user_id();
        self.listed.contains(&user) || self.vouched.contains_key(&user)
    }
}

/// A commit staged and posted, kept until the server's answer (or the fetch that follows a
/// lost one) says whether it is the group's next epoch.
struct Inflight {
    out: OutgoingCommit,
    /// The key packages it adds.
    added: Vec<Vec<u8>>,
    /// Posted, answer awaited.
    awaiting: bool,
    /// When to post it again after a failure.
    repost_at: Option<Duration>,
}

/// The server's key package bucket for this device: five, then one every twelve seconds.
struct Bucket {
    tokens_ms: u64,
    last: Duration,
}

const BUCKET_TOKEN_MS: u64 = 12_000;
const BUCKET_BURST_MS: u64 = 5 * BUCKET_TOKEN_MS;

impl Bucket {
    /// Takes one token, leaving `reserve` whole tokens; false when there is not one.
    fn take(&mut self, now: Duration, reserve: u64) -> bool {
        if self.peek(now, reserve) {
            self.tokens_ms -= BUCKET_TOKEN_MS;
            true
        } else {
            false
        }
    }

    /// Whether [`Bucket::take`] would succeed, taking nothing.
    fn peek(&mut self, now: Duration, reserve: u64) -> bool {
        let gained = u64::try_from(now.saturating_sub(self.last).as_millis()).unwrap_or(u64::MAX);
        self.last = self.last.max(now);
        self.tokens_ms = self.tokens_ms.saturating_add(gained).min(BUCKET_BURST_MS);
        self.tokens_ms >= (1 + reserve) * BUCKET_TOKEN_MS
    }

    /// When a whole token is there (a person's Retry), as of the last refill.
    fn next_token_at(&self) -> Duration {
        self.last.saturating_add(Duration::from_millis(
            BUCKET_TOKEN_MS.saturating_sub(self.tokens_ms),
        ))
    }
}

/// A device's call state.
pub struct MemberState {
    device: DeviceKey,
    identity: Identity,
    context: CallContext,
    group_id: Vec<u8>,
    claim_group: bool,
    rekey_every: Option<Duration>,
    webinar: Option<Seat>,
    audience: Audience,
    /// Moved to the stage in this epoch: its sending keys come with the re-key.
    promoted: bool,
    /// Commits refused for good in a row, in a webinar (one can be a demotion's race).
    refused: u32,
    /// Steps taken, to order what was asked and what was seen.
    steps: u64,
    phase: Phase,
    group: Option<Box<CallGroup>>,
    /// The key packages out, newest last (at most [`MAX_JOINS`]); a Welcome may name any.
    joins: Vec<OutJoin>,
    /// Welcomes naming a key package that did not open, in this join.
    bad_welcomes: u32,
    /// Removed from the group while key packages were out: waiting for a Welcome that
    /// names one, and [`Phase::Removed`] when none comes.
    removal_wait: bool,
    /// Frame keys were handed out and not yet cleared.
    keys_live: bool,
    /// The group claim has not been answered: [`Input::Retry`] claims again.
    claim_open: bool,
    /// The fresh group id a reset claim is out for (Joining only).
    resetting: Option<Vec<u8>>,
    /// When the reset claim that failed for now is posted again (the same id).
    claim_retry: Option<Duration>,
    /// The reset claim was made in this join: it is made once per join.
    reset_tried: bool,
    /// The group was replaced in this step: [`Effect::NewGroup`] follows the clear.
    new_group: bool,
    /// Pages in a row that did not move this device on while the server is ahead.
    stale_pages: u32,
    roster: Option<Vec<RosterDevice>>,
    pending: Vec<PendingKp>,
    seen: BTreeMap<u32, Seen>,
    reported: Vec<(u32, Vec<u8>)>,
    /// Commits that came before the Welcome, as `(epoch, bytes)`.
    buffered: VecDeque<(u64, Vec<u8>)>,
    bucket: Option<Bucket>,
    fetching: bool,
    refetch: bool,
    inflight: Option<Inflight>,
    /// The epoch a `409` said the group is at.
    moved_to: Option<u64>,
    next_rekey: Option<Duration>,
    /// No commit or fetch before this (after a failure, with a back-off).
    blocked_until: Option<Duration>,
    /// Consecutive failures, for the back-off.
    fails: u32,
    /// When the claim or the join began, and the last key package went out.
    join_started: Duration,
    kp_sent: Duration,
    resends: u32,
    /// When a failed claim or key package goes out again.
    retry_at: Option<Duration>,
    last_now: Duration,
    armed: Option<Duration>,
}

impl MemberState {
    /// A device that has not started; send [`Input::Begin`].
    pub fn new(cfg: Config) -> Result<Self, ConfigError> {
        if cfg.rekey_every == Some(Duration::ZERO) {
            return Err(ConfigError::ZeroRekey);
        }
        let identity =
            Identity::member(&cfg.user_id, &cfg.device_id).map_err(ConfigError::Identity)?;
        Ok(MemberState {
            device: cfg.device,
            identity,
            context: cfg.context,
            group_id: cfg.group_id,
            claim_group: cfg.claim_group,
            rekey_every: cfg.rekey_every,
            webinar: cfg.webinar,
            audience: Audience::default(),
            promoted: false,
            refused: 0,
            steps: 0,
            phase: Phase::Idle,
            group: None,
            joins: Vec::new(),
            bad_welcomes: 0,
            removal_wait: false,
            keys_live: false,
            claim_open: false,
            resetting: None,
            claim_retry: None,
            reset_tried: false,
            new_group: false,
            stale_pages: 0,
            roster: None,
            pending: Vec::new(),
            seen: BTreeMap::new(),
            reported: Vec::new(),
            buffered: VecDeque::new(),
            bucket: None,
            fetching: false,
            refetch: false,
            inflight: None,
            moved_to: None,
            next_rekey: None,
            blocked_until: None,
            fails: 0,
            join_started: Duration::ZERO,
            kp_sent: Duration::ZERO,
            resends: 0,
            retry_at: None,
            last_now: Duration::ZERO,
            armed: None,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// This device's seat in a webinar, `None` in a meeting.
    pub fn seat(&self) -> Option<Seat> {
        self.webinar
    }

    fn passive(&self) -> bool {
        self.webinar == Some(Seat::Audience)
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

    /// Key packages waiting to be added (at most [`MAX_PENDING`]).
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Commits kept for after the Welcome (at most [`MAX_BUFFERED`]).
    pub fn buffered_len(&self) -> usize {
        self.buffered.len()
    }

    /// Key packages this device has out, whose Welcome it would take (at most
    /// [`MAX_JOINS`]).
    pub fn joins_len(&self) -> usize {
        self.joins.len()
    }

    /// When each key package still out was made (the engine's clock), oldest first.
    pub fn join_births(&self) -> Vec<Duration> {
        self.joins.iter().map(|j| j.born).collect()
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

/// The wait after the `n`th failure in a row: 3 s, doubling, at most a minute.
fn backoff(n: u32) -> Duration {
    BACKOFF_BASE
        .saturating_mul(1u32 << n.saturating_sub(1).min(5))
        .min(BACKOFF_CAP)
}

/// When to try again after `kind` failed, the `n`th time in a row.
fn delay(kind: RequestFailure, n: u32) -> Duration {
    match kind {
        RequestFailure::RateLimited { retry_after } => {
            retry_after.clamp(Duration::from_secs(1), BACKOFF_CAP)
        }
        _ => backoff(n),
    }
}

/// One step: what happened at `now`, and what to do about it.
pub fn step(s: &mut MemberState, now: Duration, input: Input) -> Vec<Effect> {
    // A clock that went back is held where it was.
    let now = now.max(s.last_now);
    s.last_now = now;
    s.steps += 1;
    let mut fx = Vec::new();
    match input {
        Input::Leave => leave(s),
        Input::Retry => {
            if s.phase == Phase::Failed && s.claim_open {
                // No group is known: claim it again rather than send a key package.
                s.phase = Phase::Claiming;
                s.join_started = now;
                s.retry_at = None;
                s.fails = 0;
                fx.push(Effect::ClaimGroup {
                    group_id: s.group_id.clone(),
                    replaces: None,
                });
            } else if matches!(
                s.phase,
                Phase::Joining | Phase::Active | Phase::Failed | Phase::Removed
            ) {
                start_join(s, now, true, &mut fx);
            }
        }
        Input::Begin => {
            if s.phase == Phase::Idle {
                if s.claim_group && !s.passive() {
                    s.phase = Phase::Claiming;
                    s.claim_open = true;
                    s.join_started = now;
                    s.retry_at = None;
                    s.fails = 0;
                    fx.push(Effect::ClaimGroup {
                        group_id: s.group_id.clone(),
                        replaces: None,
                    });
                } else {
                    start_join(s, now, true, &mut fx);
                }
            }
        }
        Input::GroupClaimed(claim) if s.phase == Phase::Joining => {
            // The answer to a reset claim; any other claim is answered in Claiming.
            if let Some(new) = s.resetting.take() {
                s.claim_retry = None;
                if claim == GroupClaim::Created {
                    created_by_reset(s, now, new, &mut fx);
                } else {
                    // Refused: the packages kept for the new group are of no use.
                    s.pending.clear();
                }
            }
        }
        Input::GroupClaimed(claim) => {
            if s.phase == Phase::Claiming {
                s.claim_open = false;
                match claim {
                    GroupClaim::Taken { .. } => start_join(s, now, true, &mut fx),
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
                                s.next_rekey = s.rekey_every.map(|d| now.saturating_add(d));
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
                refresh_seen(s, now, false, &mut fx);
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
            Phase::Active => apply_commit(s, now, epoch, &commit, false, &mut fx),
            _ => {}
        },
        Input::Welcome { welcome, .. } => welcome_in(s, now, &welcome, &mut fx),
        Input::CommitAnswer(answer) => {
            if s.phase == Phase::Active && s.inflight.as_ref().is_some_and(|i| i.awaiting) {
                match answer {
                    CommitAnswer::Accepted => {
                        if let Some(i) = s.inflight.take() {
                            accepted(s, now, &i.added, &mut fx);
                        }
                    }
                    CommitAnswer::Moved { epoch } => {
                        // The staged commit stays until the fetch says whether the
                        // winner was this very commit (a lost `204`) or another.
                        if let Some(i) = s.inflight.as_mut() {
                            i.awaiting = false;
                            i.repost_at = None;
                        }
                        s.moved_to = Some(epoch);
                        if s.epoch().is_some_and(|e| e < epoch) {
                            request_fetch(s, &mut fx);
                        } else {
                            drop_staged(s);
                            s.fails = s.fails.saturating_add(1);
                            s.blocked_until = Some(now.saturating_add(backoff(s.fails)));
                        }
                    }
                }
            }
        }
        Input::CommitFailed(kind) => {
            if s.phase == Phase::Active && s.inflight.as_ref().is_some_and(|i| i.awaiting) {
                if kind == RequestFailure::Permanent && s.passive() {
                    // Demoted while it was on its way: the stage commits instead.
                    drop_staged(s);
                    request_fetch(s, &mut fx);
                } else if kind == RequestFailure::Permanent && s.webinar.is_some() && s.refused == 0
                {
                    // The demotion can be behind the refusal: `Input::Seat` says so soon.
                    s.refused = 1;
                    drop_staged(s);
                    s.fails = s.fails.saturating_add(1);
                    s.blocked_until = Some(now.saturating_add(backoff(s.fails)));
                } else if kind == RequestFailure::Permanent {
                    fail(s, Failure::Rejected, &mut fx);
                } else {
                    s.fails = s.fails.saturating_add(1);
                    if let Some(i) = s.inflight.as_mut() {
                        i.awaiting = false;
                        i.repost_at = Some(now.saturating_add(delay(kind, s.fails)));
                    }
                }
            }
        }
        Input::Commits(CommitsAfter::Page { group_id, commits }) => {
            if !group_id.is_empty() && group_id != s.group_id {
                // The call's group was replaced and this device missed the event.
                s.fetching = false;
                group_reset(s, now, group_id, &mut fx);
            } else {
                return step(s, now, Input::Commits(CommitsAfter::Commits(commits)));
            }
        }
        Input::Commits(page) => {
            s.fetching = false;
            if s.phase == Phase::Active {
                match page {
                    CommitsAfter::Page { .. } => {}
                    CommitsAfter::Gone => {
                        drop_staged(s);
                        auto_rejoin(s, now, &mut fx);
                    }
                    CommitsAfter::Commits(list) => {
                        let any = !list.is_empty();
                        let before = s.epoch();
                        for (epoch, bytes) in list {
                            if s.phase != Phase::Active {
                                break;
                            }
                            apply_commit(s, now, epoch, &bytes, true, &mut fx);
                        }
                        let progressed = s.epoch() != before;
                        fetched(s, now, any, progressed, &mut fx);
                    }
                }
            }
        }
        Input::FetchFailed(kind) => {
            if s.fetching {
                s.fetching = false;
                if kind == RequestFailure::Permanent {
                    fail(s, Failure::Rejected, &mut fx);
                } else {
                    s.fails = s.fails.saturating_add(1);
                    s.refetch = true;
                    s.blocked_until = Some(now.saturating_add(delay(kind, s.fails)));
                }
            }
        }
        Input::Resync => match s.phase {
            Phase::Active => request_fetch(s, &mut fx),
            Phase::Joining => {
                auto_rejoin(s, now, &mut fx);
                if s.phase == Phase::Joining {
                    // A device that missed `call_e2ee_group` learns the group's id from the
                    // page (`u64::MAX`: nothing to take, so never too old). Once per Resync.
                    fx.push(Effect::FetchCommits { after: u64::MAX });
                }
            }
            _ => {}
        },
        Input::KeyPackageFailed(kind) => {
            // A failure while waiting out a removal is for a key package already out.
            if s.phase == Phase::Joining && !s.removal_wait {
                if kind == RequestFailure::Permanent {
                    fail(s, Failure::Rejected, &mut fx);
                } else {
                    s.fails = s.fails.saturating_add(1);
                    s.retry_at = Some(now.saturating_add(delay(kind, s.fails)));
                }
            }
        }
        Input::ClaimFailed(kind) if s.phase == Phase::Joining => {
            if s.resetting.is_some() {
                if kind == RequestFailure::Permanent {
                    clear_reset(s);
                    s.pending.clear();
                } else {
                    // The server may have reset and the answer been lost: post the same
                    // claim again (it is idempotent for its creator) until JOIN_TIMEOUT.
                    s.fails = s.fails.saturating_add(1);
                    s.claim_retry = Some(now.saturating_add(delay(kind, s.fails)));
                }
            }
        }
        Input::ClaimFailed(kind) => {
            if s.phase == Phase::Claiming {
                if kind == RequestFailure::Permanent && s.passive() {
                    // Demoted meanwhile: an attendee is added by the stage.
                    s.claim_open = false;
                    start_join(s, now, true, &mut fx);
                } else if kind == RequestFailure::Permanent {
                    fail(s, Failure::Rejected, &mut fx);
                } else {
                    s.fails = s.fails.saturating_add(1);
                    s.retry_at = Some(now.saturating_add(delay(kind, s.fails)));
                }
            }
        }
        Input::Wake => s.armed = None,
        Input::GroupReset { group_id } => group_reset(s, now, group_id, &mut fx),
        Input::Seat(seat) => seat_changed(s, now, seat, &mut fx),
        Input::AudienceChanged => s.audience.changed = true,
        Input::Audience(users) => audience_in(s, now, users, &mut fx),
        Input::AudienceFailed(kind) => {
            if std::mem::take(&mut s.audience.asking) {
                s.audience.fails = s.audience.fails.saturating_add(1);
                s.audience.changed = true;
                s.audience.retry_at = Some(now.saturating_add(delay(kind, s.audience.fails)));
            }
        }
    }
    settle(s, now, &mut fx);
    if s.keys_live && s.phase != Phase::Active {
        s.keys_live = false;
        fx.push(Effect::ClearKeys);
    }
    if std::mem::take(&mut s.new_group) {
        fx.push(Effect::NewGroup);
    }
    fx
}

/// The person's role changed (webinars only).
fn seat_changed(s: &mut MemberState, now: Duration, seat: Seat, fx: &mut Vec<Effect>) {
    if s.webinar.is_none_or(|old| old == seat) || s.phase == Phase::Left {
        return;
    }
    s.webinar = Some(seat);
    s.refused = 0;
    match seat {
        Seat::Audience => {
            s.promoted = false;
            // A posted commit keeps its answer: the server may have taken it.
            if s.inflight.as_ref().is_some_and(|i| !i.awaiting) {
                drop_staged(s);
            }
            s.pending.clear();
            clear_reset(s);
            s.audience.vouched.clear();
            if s.phase == Phase::Active {
                fx.push(Effect::StopSending);
            }
        }
        Seat::Stage => {
            s.audience.changed = true;
            if s.phase == Phase::Active {
                // No sending key of this epoch is made: one may have been used before a
                // demotion. The new epoch's come with the re-key, or with any commit first.
                s.promoted = true;
                s.next_rekey = Some(now);
            }
        }
    }
    if s.phase == Phase::Active {
        report_unknown(s, fx);
    }
}

/// The attendee list arrived.
fn audience_in(s: &mut MemberState, now: Duration, users: Vec<String>, fx: &mut Vec<Effect>) {
    if !std::mem::take(&mut s.audience.asking) {
        return;
    }
    let asked = s.audience.asked_step;
    s.audience.fails = 0;
    s.audience.retry_at = None;
    s.audience.listed = users.into_iter().map(String::into_bytes).collect();
    s.audience.vouched.retain(|_, (step, _)| *step > asked);
    if s.phase == Phase::Active {
        refresh_seen(s, now, true, fx);
        report_unknown(s, fx);
    }
}

/// Asks for the attendee list when it is needed, one at a time; else when it will be.
fn settle_audience(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) -> Option<Duration> {
    if s.webinar != Some(Seat::Stage) || s.audience.asking {
        return None;
    }
    let wanted = if s.audience.changed || s.seen.values().any(Seen::unconfirmed) {
        now
    } else {
        s.audience
            .vouched
            .values()
            .map(|(_, at)| at.saturating_add(VOUCH_CHECK))
            .min()?
    };
    let at = s.audience.retry_at.map_or(wanted, |t| wanted.max(t));
    if now < at {
        return Some(at);
    }
    s.audience.asking = true;
    s.audience.asked_step = s.steps;
    s.audience.changed = false;
    s.audience.retry_at = None;
    fx.push(Effect::FetchAudience);
    None
}

fn clear_reset(s: &mut MemberState) {
    s.resetting = None;
    s.claim_retry = None;
}

fn leave(s: &mut MemberState) {
    s.phase = Phase::Left;
    s.group = None;
    clear_reset(s);
    s.joins.clear();
    s.removal_wait = false;
    s.pending.clear();
    s.buffered.clear();
    s.inflight = None;
    s.fetching = false;
    s.refetch = false;
    s.retry_at = None;
}

/// Gives up until [`Input::Retry`]: the staged commit is dropped, the group state kept.
fn fail(s: &mut MemberState, why: Failure, fx: &mut Vec<Effect>) {
    drop_staged(s);
    s.phase = Phase::Failed;
    clear_reset(s);
    s.fetching = false;
    s.refetch = false;
    s.retry_at = None;
    s.joins.clear();
    s.removal_wait = false;
    fx.push(Effect::Failed(why));
}

/// A key package this device sent that no Welcome has used yet, and when it was made.
struct OutJoin {
    join: PendingJoin,
    born: Duration,
}

/// A key package of this device's key, as the server's bucket allows (`reserve` whole
/// tokens stay for a person's Retry). False when the budget is spent.
fn send_key_package(
    s: &mut MemberState,
    now: Duration,
    reserve: u64,
    fx: &mut Vec<Effect>,
) -> bool {
    let bucket = s.bucket.get_or_insert(Bucket {
        tokens_ms: BUCKET_BURST_MS,
        last: now,
    });
    if !bucket.take(now, reserve) {
        return false;
    }
    match PendingJoin::new(&s.device, s.identity.clone()) {
        Ok((pending, kp)) => {
            if s.joins.len() == MAX_JOINS {
                s.joins.remove(0);
            }
            s.joins.push(OutJoin {
                join: pending,
                born: now,
            });
            s.kp_sent = now;
            fx.push(Effect::SendKeyPackage(kp));
        }
        Err(_) => fail(s, Failure::CreateFailed, fx),
    }
    true
}

/// Whether the server's bucket would take another key package now.
fn budget_allows(s: &mut MemberState, now: Duration, manual: bool) -> bool {
    let bucket = s.bucket.get_or_insert(Bucket {
        tokens_ms: BUCKET_BURST_MS,
        last: now,
    });
    bucket.peek(now, u64::from(!manual))
}

/// A fresh key package: `Joining`, whatever it was in before. `manual` is a person's
/// choice (or the first join), which may spend the last token.
fn start_join(s: &mut MemberState, now: Duration, manual: bool, fx: &mut Vec<Effect>) {
    if !budget_allows(s, now, manual) {
        // The server would refuse another. A join that is waiting is left alone; anything
        // else stops, once, with the state as it was.
        if s.phase != Phase::Joining {
            rejoin_refused(s, fx);
        }
        return;
    }
    let from_group = s.phase == Phase::Active;
    s.group = None;
    s.phase = Phase::Joining;
    s.buffered.clear();
    s.inflight = None;
    s.fetching = false;
    s.refetch = false;
    s.moved_to = None;
    s.stale_pages = 0;
    s.fails = 0;
    s.retry_at = None;
    s.resends = 0;
    s.bad_welcomes = 0;
    s.removal_wait = false;
    clear_reset(s);
    s.reset_tried = false;
    s.join_started = now;
    send_key_package(s, now, u64::from(!manual), fx);
    if from_group {
        fx.push(Effect::Rejoining);
    }
    s.seen.clear();
    s.reported.clear();
}

/// The key package budget is spent: stop, saying when a Retry can work.
fn rejoin_refused(s: &mut MemberState, fx: &mut Vec<Effect>) {
    let retry_at = s
        .bucket
        .as_ref()
        .map_or(s.last_now, |b| b.next_token_at().max(s.last_now));
    fail(s, Failure::TooManyRejoins { retry_at }, fx);
}

/// Joins again by itself, if the server's rate allows it.
fn auto_rejoin(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    start_join(s, now, false, fx);
}

/// The reset claim was accepted: this device made the call's new group, alone in epoch 0.
/// The key packages kept meanwhile are committed once it is Active.
fn created_by_reset(s: &mut MemberState, now: Duration, new: Vec<u8>, fx: &mut Vec<Effect>) {
    match CallGroup::create(&s.device, s.identity.clone(), &new, &s.context) {
        Ok(g) => {
            s.group_id = new;
            s.group = Some(Box::new(g));
            s.phase = Phase::Active;
            s.joins.clear();
            s.buffered.clear();
            s.retry_at = None;
            s.bad_welcomes = 0;
            s.removal_wait = false;
            s.next_rekey = s.rekey_every.map(|d| now.saturating_add(d));
            fx.push(Effect::NewGroup);
            entered(s, now, fx);
        }
        Err(_) => fail(s, Failure::CreateFailed, fx),
    }
}

/// Another device replaced the call's group with `group_id`: adopt it. A device in the old
/// group (or claiming it) joins the new one; one already waiting for a Welcome keeps its key
/// packages (the server hands them to the new group's creator) and its clock starts again.
fn group_reset(s: &mut MemberState, now: Duration, group_id: Vec<u8>, fx: &mut Vec<Effect>) {
    if s.phase == Phase::Left || group_id == s.group_id {
        return;
    }
    s.group_id = group_id;
    s.buffered.clear();
    clear_reset(s);
    s.claim_open = false;
    s.new_group = true;
    match s.phase {
        Phase::Active | Phase::Claiming => auto_rejoin(s, now, fx),
        Phase::Joining => {
            s.join_started = now;
            s.kp_sent = now;
            s.bad_welcomes = 0;
            s.reset_tried = false;
            // Packages kept for a reset claim are for a group nobody made.
            s.pending.clear();
        }
        _ => {}
    }
}

fn timed_out(s: &mut MemberState, fx: &mut Vec<Effect>) {
    fail(s, Failure::JoinTimedOut, fx);
}

fn welcome_in(s: &mut MemberState, now: Duration, welcome: &[u8], fx: &mut Vec<Effect>) {
    if s.phase != Phase::Joining {
        return;
    }
    let mut keep = Vec::new();
    let mut spent = false;
    let mut unopened = false;
    let mut joined = None;
    let mut rest = std::mem::take(&mut s.joins).into_iter();
    for out in rest.by_ref() {
        let born = out.born;
        match out.join.join_keeping(welcome, &s.group_id, &s.context) {
            Ok(group) => {
                joined = Some(group);
                break;
            }
            Err(refused) => {
                unopened |= refused.named && refused.pending.is_some();
                match refused.pending {
                    Some(join) => keep.push(OutJoin { join, born }),
                    None => spent = true,
                }
            }
        }
    }
    // The key packages not used stay: another commit may add one of them (a resent
    // package replaces this device's leaf), and its Welcome then names it.
    keep.extend(rest);
    s.joins = keep;
    if let Some(group) = joined {
        s.group = Some(Box::new(group));
        s.phase = Phase::Active;
        s.retry_at = None;
        s.bad_welcomes = 0;
        s.removal_wait = false;
        s.next_rekey = s.rekey_every.map(|d| now.saturating_add(d));
        entered(s, now, fx);
        let mut buffered: Vec<_> = s.buffered.drain(..).collect();
        buffered.sort_by_key(|(e, _)| *e);
        for (epoch, bytes) in buffered {
            if s.phase != Phase::Active {
                break;
            }
            apply_commit(s, now, epoch, &bytes, false, fx);
        }
        return;
    }
    // A Welcome that names none of our key packages is a stale or foreign one: ignored. One
    // that names one and does not open leaves it usable, a few times.
    if unopened {
        s.bad_welcomes = s.bad_welcomes.saturating_add(1);
        if s.bad_welcomes >= MAX_BAD_WELCOMES {
            fail(s, Failure::WelcomeRefused, fx);
            return;
        }
    }
    if spent && s.joins.is_empty() {
        fail(s, Failure::WelcomeRefused, fx);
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
    let Some(group) = s.group.as_ref() else {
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
    if let Some(i) = s.inflight.as_ref() {
        if i.out.commit == bytes {
            // The commit the server took is the one staged here: its answer was lost.
            if let Some(i) = s.inflight.take() {
                accepted(s, now, &i.added, fx);
            }
            return;
        }
        // Another commit won this epoch.
        drop_staged(s);
    }
    let Some(group) = s.group.as_mut() else {
        return;
    };
    match group.process_commit(bytes) {
        Ok(outcome) if outcome.removed_self => removed_by_commit(s, now, fx),
        Ok(_) => entered(s, now, fx),
        Err(_) => auto_rejoin(s, now, fx),
    }
}

/// A page of commits was applied: what is left of a staged commit or a `409`. `progressed`
/// is whether the page moved this device to a newer epoch.
fn fetched(s: &mut MemberState, now: Duration, any: bool, progressed: bool, fx: &mut Vec<Effect>) {
    if s.phase != Phase::Active {
        return;
    }
    if s.refetch {
        // Something newer was seen while this page was out (a `409`, a frame): the page
        // asked for after it decides, not this one.
        return;
    }
    if s.inflight.as_ref().is_some_and(|i| !i.awaiting) {
        // Not in the page: it did not make it.
        drop_staged(s);
    }
    match (s.moved_to, s.epoch()) {
        (Some(m), Some(e)) if e < m => {
            if !any {
                // The server says it is ahead and has nothing to give: join again.
                s.moved_to = None;
                s.stale_pages = 0;
                auto_rejoin(s, now, fx);
            } else if progressed {
                s.stale_pages = 0;
                s.refetch = true;
            } else {
                // Commits that do not move this device on: ask again a few times, slowly,
                // then join again.
                s.stale_pages += 1;
                if s.stale_pages >= MAX_STALE_PAGES {
                    s.moved_to = None;
                    s.stale_pages = 0;
                    auto_rejoin(s, now, fx);
                } else {
                    s.fails = s.fails.saturating_add(1);
                    s.blocked_until = Some(now.saturating_add(backoff(s.fails)));
                    s.refetch = true;
                }
            }
        }
        _ => {
            s.moved_to = None;
            s.stale_pages = 0;
        }
    }
}

fn request_fetch(s: &mut MemberState, fx: &mut Vec<Effect>) {
    if s.fetching {
        // Something new was seen meanwhile: ask again after this answer.
        s.refetch = true;
        return;
    }
    if let Some(epoch) = s.epoch() {
        s.fetching = true;
        s.refetch = false;
        fx.push(Effect::FetchCommits { after: epoch });
    }
}

/// This device's leaf was removed by a commit. With key packages still out the commit may
/// be the one that replaces its leaf by a resent package, whose Welcome follows: wait for
/// it (no new key package) and end removed when none comes.
fn removed_by_commit(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    if s.joins.is_empty() {
        removed(s, fx);
        return;
    }
    s.group = None;
    s.phase = Phase::Joining;
    s.pending.clear();
    s.buffered.clear();
    s.inflight = None;
    s.fetching = false;
    s.refetch = false;
    s.moved_to = None;
    s.stale_pages = 0;
    s.fails = 0;
    s.retry_at = None;
    s.resends = MAX_RESENDS;
    s.bad_welcomes = 0;
    s.removal_wait = true;
    s.join_started = now;
    s.seen.clear();
    s.reported.clear();
    fx.push(Effect::Rejoining);
}

fn removed(s: &mut MemberState, fx: &mut Vec<Effect>) {
    s.phase = Phase::Removed;
    s.group = None;
    s.removal_wait = false;
    s.joins.clear();
    s.pending.clear();
    s.buffered.clear();
    s.inflight = None;
    s.fetching = false;
    s.refetch = false;
    fx.push(Effect::Removed);
}

/// The staged commit lost: dropped, the group stays in its epoch.
fn drop_staged(s: &mut MemberState) {
    if s.inflight.take().is_some()
        && let Some(g) = s.group.as_mut()
    {
        let _ = g.discard_commit();
    }
}

/// The staged commit was accepted: its epoch is this device's now.
fn accepted(s: &mut MemberState, now: Duration, added: &[Vec<u8>], fx: &mut Vec<Effect>) {
    let Some(g) = s.group.as_mut() else {
        return;
    };
    if g.confirm_commit().is_err() {
        auto_rejoin(s, now, fx);
        return;
    }
    s.refused = 0;
    s.pending.retain(|p| !added.contains(&p.bytes));
    s.next_rekey = s.rekey_every.map(|d| now.saturating_add(d));
    entered(s, now, fx);
}

/// The group entered a new epoch: its keys, the roster check, the key packages it used.
fn entered(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    let Some(group) = s.group.as_ref() else {
        return;
    };
    if let Ok(mut keys) = group.epoch_keys() {
        if s.passive() {
            // An attendee sends nothing: its sending keys end here.
            for stream in Stream::ALL {
                drop(keys.take_sender(stream));
            }
        }
        s.keys_live = true;
        fx.push(Effect::Keys(Box::new(keys)));
    }
    s.pending
        .retain(|p| !group.contains_key_package(&p.bytes).unwrap_or(false));
    s.fails = 0;
    if std::mem::take(&mut s.promoted) {
        s.next_rekey = s.rekey_every.map(|d| now.saturating_add(d));
    }
    refresh_seen(s, now, false, fx);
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
/// A leaf whose credential is no Parla identity never matches. In a webinar a leaf of nobody
/// on the roster is the attendee list's to match; `listed` when one has just arrived.
fn refresh_seen(s: &mut MemberState, now: Duration, listed: bool, fx: &mut Vec<Effect>) {
    if s.roster.is_none() {
        return;
    }
    let Some(group) = s.group.as_ref() else {
        return;
    };
    let entries = roster_entries(s);
    let on_stage: Vec<Identity> = s
        .roster
        .iter()
        .flatten()
        .filter_map(roster_identity)
        .collect();
    let asked = s.audience.asked_step;
    // A leaf the list itself no longer names needs no second list to say so.
    let step = if listed { asked } else { s.steps };
    let own = group.own_leaf();
    let mut seen = BTreeMap::new();
    let webinar = s.webinar.is_some();
    let mut fresh = |leaf: u32, identity: Option<Identity>, key: Vec<u8>, on: bool| {
        let audience = webinar && identity.as_ref().is_some_and(|i| !on_stage.contains(i));
        let on = on || audience && identity.as_ref().is_some_and(|i| s.audience.names(i));
        let mut e = s
            .seen
            .remove(&leaf)
            .filter(|e| e.identity == identity && e.key == key)
            .unwrap_or(Seen {
                identity: identity.clone(),
                key: key.clone(),
                matched: false,
                unmatched_since: None,
                key_warned: false,
                audience,
                unmatched_step: step,
                confirmed: None,
            });
        e.audience = audience;
        if on {
            e.matched = true;
            e.unmatched_since = None;
            e.confirmed = None;
        } else if e.unmatched_since.is_none() {
            e.unmatched_since = Some(now);
            e.unmatched_step = step;
        }
        if listed && e.unconfirmed() && asked >= e.unmatched_step {
            e.confirmed = Some(now);
        }
        e
    };
    for l in group.roster().into_iter().filter(|l| l.leaf != own) {
        let on = entries
            .iter()
            .any(|e| e.identity == l.identity && e.identity_key == l.signature_key);
        let mut e = fresh(
            l.leaf,
            Some(l.identity.clone()),
            l.signature_key.clone(),
            on,
        );
        // A roster device that registered another key: its leaf goes, the person is told.
        if !on
            && e.matched
            && !e.key_warned
            && entries
                .iter()
                .any(|x| x.identity == l.identity && x.identity_key != l.signature_key)
        {
            e.key_warned = true;
            if let Identity::Member { user_id, device_id } = &l.identity {
                fx.push(Effect::DeviceKeyChanged {
                    user: user_id.clone(),
                    device: device_id.clone(),
                });
            }
        }
        seen.insert(l.leaf, e);
    }
    for (leaf, key) in group.foreign_leaves() {
        seen.insert(leaf, fresh(leaf, None, key, false));
    }
    s.seen = seen;
}

/// The leaves nobody vouches for. The audience is never on the roster, so in a webinar the
/// stage names one only when the attendee list never did, and an attendee (who has no list)
/// only a leaf that is no Parla identity.
fn report_unknown(s: &mut MemberState, fx: &mut Vec<Effect>) {
    let passive = s.passive();
    let unknown: Vec<UnknownLeaf> = s
        .seen
        .iter()
        .filter(|(_, e)| {
            e.unmatched_since.is_some()
                && (!e.audience || !passive && e.confirmed.is_some() && !e.matched)
        })
        .map(|(leaf, e)| UnknownLeaf {
            leaf: *leaf,
            identity: e.identity.clone(),
            signature_key: e.key.clone(),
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
    // While the group claim is out a package is kept for the group it will make.
    // The same while a reset claim is out: the server hands the kept ones to its creator.
    let resetting = s.phase == Phase::Joining && s.resetting.is_some();
    if s.passive() || !(matches!(s.phase, Phase::Active | Phase::Claiming) || resetting) {
        return;
    }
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
    if s.webinar.is_some() && vouched.as_ref() == Some(&key) {
        s.audience
            .vouched
            .insert(identity.media_user_id(), (s.steps, now));
    }
    if let Some(group) = s.group.as_ref()
        && group.contains_key_package(&key_package).unwrap_or(true)
    {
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

/// Is this key package's key the one the roster (or, in a webinar, the server) names?
fn authorised(s: &MemberState, p: &PendingKp) -> bool {
    let Some(roster) = &s.roster else {
        return false;
    };
    match roster
        .iter()
        .find(|d| d.device == p.device && d.user == p.user)
    {
        Some(d) => d.identity_key.as_deref() == Some(p.key.as_slice()),
        None => s.webinar.is_some() && p.vouched.as_deref() == Some(p.key.as_slice()),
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
        if let Some(at) = e.remove_at() {
            w.removes.push((*leaf, at));
        }
    }
    let leaves = group.roster();
    let own = group.own_leaf();
    for (i, p) in s.pending.iter().enumerate() {
        if !authorised(s, p) {
            continue;
        }
        let due = p.since.saturating_add(BATCH_WAIT);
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

/// After every step: the deadlines that passed, the commit this device is the one to make,
/// and the one deadline to arm.
fn settle(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    let mut wake: Option<Duration> = None;
    // Each key package out lives from its own birth, whatever joins came after it.
    s.joins.retain(|j| now.saturating_sub(j.born) < PENDING_TTL);
    let expiry = s
        .joins
        .iter()
        .map(|j| j.born.saturating_add(PENDING_TTL))
        .min();
    match s.phase {
        Phase::Claiming => {
            let deadline = s.join_started.saturating_add(JOIN_TIMEOUT);
            if now >= deadline {
                timed_out(s, fx);
            } else {
                if s.retry_at.is_some_and(|t| now >= t) {
                    s.retry_at = None;
                    fx.push(Effect::ClaimGroup {
                        group_id: s.group_id.clone(),
                        replaces: None,
                    });
                }
                wake = min_of(Some(deadline), s.retry_at.unwrap_or(deadline));
            }
        }
        Phase::Joining => {
            let deadline = s.join_started.saturating_add(JOIN_TIMEOUT);
            if now >= deadline {
                if s.removal_wait {
                    removed(s, fx);
                } else {
                    timed_out(s, fx);
                }
            } else {
                let reset_at = s.join_started.saturating_add(RESET_AFTER);
                let may_reset = !s.removal_wait && !s.reset_tried && !s.passive();
                if may_reset
                    && now >= reset_at
                    && let Ok(id) = call_crypto::random_group_id()
                {
                    s.reset_tried = true;
                    s.resetting = Some(id.to_vec());
                    fx.push(Effect::ClaimGroup {
                        group_id: id.to_vec(),
                        replaces: Some(s.group_id.clone()),
                    });
                } else if s.claim_retry.is_some_and(|t| now >= t)
                    && let Some(id) = s.resetting.clone()
                {
                    s.claim_retry = None;
                    fx.push(Effect::ClaimGroup {
                        group_id: id,
                        replaces: Some(s.group_id.clone()),
                    });
                }
                let resend_at = s.kp_sent.saturating_add(JOIN_RESEND);
                let send = if s.retry_at.is_some_and(|t| now >= t) {
                    s.retry_at = None;
                    true
                } else if s.retry_at.is_none()
                    && s.resetting.is_none()
                    && s.resends < MAX_RESENDS
                    && now >= resend_at
                {
                    s.resends += 1;
                    true
                } else {
                    false
                };
                if send {
                    send_key_package(s, now, 1, fx);
                }
                wake = Some(deadline);
                if let Some(t) = s.retry_at {
                    wake = min_of(wake, t);
                } else if s.resends < MAX_RESENDS && s.resetting.is_none() {
                    wake = min_of(wake, s.kp_sent.saturating_add(JOIN_RESEND));
                }
                if may_reset && !s.reset_tried {
                    wake = min_of(wake, reset_at);
                }
                if let Some(t) = s.claim_retry {
                    wake = min_of(wake, t);
                }
            }
        }
        Phase::Active => {
            wake = settle_active(s, now, fx);
            if s.phase == Phase::Active
                && let Some(t) = settle_audience(s, now, fx)
            {
                wake = min_of(wake, t);
            }
        }
        _ => {}
    }
    if s.phase == Phase::Joining && s.removal_wait && s.joins.is_empty() {
        removed(s, fx);
    }
    if let Some(e) = expiry {
        wake = min_of(wake, e);
    }
    if matches!(s.phase, Phase::Removed | Phase::Failed | Phase::Left) {
        wake = None;
    }
    if wake != s.armed {
        s.armed = wake;
        fx.push(Effect::Wake(wake));
    }
}

fn settle_active(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) -> Option<Duration> {
    let mut wake: Option<Duration> = None;
    s.pending
        .retain(|p| now.saturating_sub(p.since) < PENDING_TTL);
    if s.blocked_until.is_some_and(|b| now >= b) {
        s.blocked_until = None;
    }
    if s.blocked_until.is_none() && s.refetch {
        request_fetch(s, fx);
    }
    if !s.fetching {
        match s.inflight.as_ref().map(|i| (i.awaiting, i.repost_at)) {
            // A failed post goes out again, the same commit.
            Some((false, Some(t))) => {
                if now >= t {
                    if let Some(i) = s.inflight.as_mut() {
                        i.awaiting = true;
                        i.repost_at = None;
                        fx.push(Effect::PostCommit(i.out.clone()));
                    }
                } else {
                    wake = min_of(wake, t);
                }
            }
            Some(_) => {}
            // An attendee commits nothing.
            None if s.blocked_until.is_none() && !s.passive() => {
                for _ in 0..MAX_PENDING + 2 {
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
                    && s.blocked_until.is_none()
                    && let Some(due) = s.next_rekey
                {
                    if now >= due {
                        rekey(s, now, fx);
                    } else {
                        wake = min_of(wake, due);
                    }
                }
            }
            None => {}
        }
    }
    // Last, so a back-off set above is not missed.
    if let Some(b) = s.blocked_until {
        wake = min_of(wake, b);
    }
    wake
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
    // A leaf the roster does not vouch for (its key is not the registered one) is no
    // committer, whatever identity it claims.
    let own = group.own_leaf();
    let usable: Vec<RosterLeaf> = group
        .roster()
        .into_iter()
        .filter(|l| {
            l.leaf == own
                || s.seen
                    .get(&l.leaf)
                    .is_some_and(|e| e.unmatched_since.is_none())
        })
        .collect();
    let order = committer::order(&committer::leaves(&usable), &roster_ids);
    let Some(me) = order.iter().position(|l| *l == own) else {
        return Turn::Never;
    };
    let n = order.len();
    let first = if now < base {
        0
    } else {
        let rounds = (now - base).as_millis() / FAILOVER.as_millis();
        usize::try_from(rounds).unwrap_or(usize::MAX).min(1 << 24)
    };
    let k = (first..first + n)
        .find(|k| k % n == me)
        .expect("a full round contains every position");
    let wait = FAILOVER.saturating_mul(u32::try_from(k).unwrap_or(u32::MAX));
    let due = base.saturating_add(wait);
    if due <= now { Turn::Now } else { Turn::At(due) }
}

/// Whether a key package stages as a commit of its own (the staged commit is dropped).
/// `removes` are the leaves the real commit would remove with it (the old leaf of a device
/// that joined again), or the group refuses the package for repeating that leaf's key.
fn stages_alone(group: &mut CallGroup, removes: &[u32], key_package: &[u8]) -> bool {
    match group.commit_changes(removes, &[key_package.to_vec()]) {
        Ok(_) => {
            let _ = group.discard_commit();
            true
        }
        Err(_) => false,
    }
}

/// Stages and posts the commit of everything due. False when nothing was staged but the
/// key packages that would not stage were dropped (the caller asks again); true when a
/// commit is out or a retry is set.
fn commit(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) -> bool {
    let w = work(s);
    let Some(group) = s.group.as_ref() else {
        return false;
    };
    let leaves = group.roster();
    let mut chosen: Vec<usize> = w
        .adds
        .iter()
        .filter(|(_, t)| *t <= now)
        .map(|(i, _)| *i)
        .take(MAX_ADDS_PER_COMMIT)
        .collect();
    let unmatched: Vec<u32> = w
        .removes
        .iter()
        .filter(|(leaf, t)| {
            *t <= now
                && s.seen
                    .get(leaf)
                    .is_some_and(|e| e.remove_at().is_some_and(|at| at <= now))
        })
        .map(|(leaf, _)| *leaf)
        .collect();
    let identities: Vec<Identity> = s.pending.iter().map(|p| p.identity.clone()).collect();
    // A replaced leaf only goes with the add that replaces it.
    let removes_for = |chosen: &[usize]| -> Vec<u32> {
        let mut r = unmatched.clone();
        for (leaf, t) in &w.removes {
            if *t <= now
                && chosen.iter().any(|i| {
                    leaves
                        .iter()
                        .any(|l| l.leaf == *leaf && l.identity == identities[*i])
                })
            {
                r.push(*leaf);
            }
        }
        r.sort_unstable();
        r.dedup();
        r
    };
    let mut dropped: Vec<usize> = Vec::new();
    let mut posted = None;
    loop {
        let removes = removes_for(&chosen);
        if chosen.is_empty() && removes.is_empty() {
            break;
        }
        let bytes: Vec<Vec<u8>> = chosen.iter().map(|i| s.pending[*i].bytes.clone()).collect();
        let Some(group) = s.group.as_mut() else {
            return false;
        };
        match group.commit_changes(&removes, &bytes) {
            Ok(c) => {
                let devices = chosen
                    .iter()
                    .map(|i| s.pending[*i].device.clone())
                    .collect();
                posted = Some((
                    OutgoingCommit {
                        epoch: c.epoch,
                        commit: c.commit,
                        welcome: c.welcome,
                        welcome_to: devices,
                    },
                    bytes,
                ));
                break;
            }
            Err(_) if chosen.is_empty() => {
                s.fails = s.fails.saturating_add(1);
                s.blocked_until = Some(now.saturating_add(backoff(s.fails)));
                break;
            }
            Err(_) => {
                // Find the packages that cannot be added; if each stages alone the batch
                // is what fails (a key two of them share): commit one at a time.
                let offenders: Vec<usize> = chosen
                    .iter()
                    .copied()
                    .filter(|i| !stages_alone(group, &removes_for(&[*i]), &s.pending[*i].bytes))
                    .collect();
                if !offenders.is_empty() {
                    chosen.retain(|i| !offenders.contains(i));
                    dropped.extend(offenders);
                } else if chosen.len() > 1 {
                    chosen.truncate(1);
                } else {
                    dropped.append(&mut chosen);
                }
            }
        }
    }
    let mut i = 0;
    s.pending.retain(|_| {
        let drop = dropped.contains(&i);
        i += 1;
        !drop
    });
    if let Some((out, added)) = posted {
        fx.push(Effect::PostCommit(out.clone()));
        s.inflight = Some(Inflight {
            out,
            added,
            awaiting: true,
            repost_at: None,
        });
        return true;
    }
    // A retry is set (true), or only unusable packages went (false: ask again).
    s.blocked_until.is_some()
}

/// The hourly re-key of this device's own leaf. The next one is set when it is accepted.
fn rekey(s: &mut MemberState, now: Duration, fx: &mut Vec<Effect>) {
    let Some(group) = s.group.as_mut() else {
        return;
    };
    match group.commit_update() {
        Ok(c) => {
            let out = OutgoingCommit {
                epoch: c.epoch,
                commit: c.commit,
                welcome: None,
                welcome_to: Vec::new(),
            };
            fx.push(Effect::PostCommit(out.clone()));
            s.inflight = Some(Inflight {
                out,
                added: Vec::new(),
                awaiting: true,
                repost_at: None,
            });
        }
        Err(_) => {
            s.fails = s.fails.saturating_add(1);
            s.blocked_until = Some(now.saturating_add(backoff(s.fails)));
        }
    }
}
