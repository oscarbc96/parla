//! The decisions of a driver, with no IO and no clock of its own: which host requests are out and
//! when they give up, the media link (connecting, up, lost, failed) and how it rejoins, where a
//! person's Retry goes, what a leave ends, and the notifications that wait for the glue to flush
//! them. The glue (the browser app's call module) feeds it events with `now` on its own clock,
//! executes the [`Cmd`]s that come out, and arms one timer for [`Driver::next_wake`]: the
//! engine's deadline, a host request's, the rejoin's and the stable-link check are all that one
//! timer, so nothing here needs a timer of its own.
//!
//! The rules it keeps:
//!
//! - Every host request has a deadline ([`REQUEST_TIMEOUT`]). On expiry it is answered as a
//!   dropped connection (a transient failure for the engine) and its id is forgotten, so a late
//!   answer is for nobody and the engine's in-flight state never stays set.
//! - A rejoin (fresh transports from the host) has a deadline too ([`REJOIN_TIMEOUT`]); on expiry
//!   the link is [`Link::Failed`], which a Retry can leave.
//! - Rejoins are counted and spaced ([`rejoin_backoff`]); the count starts over only once the
//!   link has stayed up for [`STABLE_UP`], and past [`MAX_REJOINS`] the link fails.
//! - A Retry goes to what failed: a failed media link reconnects the media only; the engine
//!   gets [`Host::Retry`] only when the engine itself is failed or removed.
//! - After a leave nothing happens any more: every method is a no-op.
//! - The host is told through a queue ([`Driver::take_notifications`]) the glue flushes after
//!   the current handler has returned, never from inside one.

use std::time::Duration;

use call_crypto::{EpochKeys, SafetyCode};

use crate::engine::{Failure, Input, Phase, RosterDevice, Seat};
use crate::port::{Action, Host, Notice, Port, Request};

/// How long a request to the host may stay unanswered.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the host may take to answer a rejoin.
pub const REJOIN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the media must stay up before the rejoin count starts over.
pub const STABLE_UP: Duration = Duration::from_secs(30);
/// How many times in a row the media may be lost, or fail to connect on every transport, before
/// the link fails.
pub const MAX_REJOINS: u32 = 3;
/// The wait before the second rejoin; it doubles each time.
const BACKOFF_BASE: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// The wait before the `n`th rejoin in a row (1 is the first): none, then 2 s, 4 s, ... up to 30 s.
pub fn rejoin_backoff(n: u32) -> Duration {
    match n {
        0 | 1 => Duration::ZERO,
        n => BACKOFF_BASE
            .saturating_mul(1u32 << (n - 2).min(16))
            .min(BACKOFF_MAX),
    }
}

/// The delay of a timer for `to`, from `now`, in whole milliseconds: at least 1 (it never fires
/// early) and at most `i32::MAX` (what `setTimeout` takes), never wrapped.
pub fn delay_ms(now: Duration, to: Duration) -> i32 {
    let ms = to.saturating_sub(now).as_millis().saturating_add(1);
    i32::try_from(ms).unwrap_or(i32::MAX)
}

/// The media link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Up,
    Lost,
    Failed,
}

impl Link {
    pub fn name(self) -> &'static str {
        match self {
            Link::Connecting => "connecting",
            Link::Up => "up",
            Link::Lost => "lost",
            Link::Failed => "failed",
        }
    }
}

/// What the glue does, in order.
#[derive(Debug)]
pub enum Cmd {
    /// Make this host request and answer with [`Driver::answer`] and the same `id`.
    Ask { id: u64, req: Request },
    /// `FrameKeys::reset`.
    ResetKeys,
    /// `FrameKeys::restart`: the call's group was replaced and its epochs begin again at 0.
    NewGroup,
    /// `FrameKeys::install`, then deliver the packets it gives to the media, then tell
    /// [`Driver::keys_installed`].
    InstallKeys(Box<EpochKeys>),
    /// `FrameKeys::stop_sending`: the person moved to the audience.
    StopSending,
    /// The person's role changed: in the audience stop every capture; on the stage the
    /// microphone and the camera may open again (both are off until the person turns them on).
    Seat(Seat),
    /// Connect the media over the plan's `n`th transport.
    TryTransport(usize),
    /// The media is up: the tick, the microphone and the camera.
    MediaUp,
    /// Stop the media and take its tiles away.
    DropMedia,
    /// Ask the host for fresh transports (`host.rejoin`) and answer with
    /// [`Driver::rejoin_answer`] and the same `id`.
    AskRejoin { id: u64 },
}

/// What the host is told, once the glue flushes the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notify {
    /// `onState`.
    State,
    /// `setMedia`: the microphone or camera was turned off by the module.
    Media,
}

/// What the state the host sees is made of, apart from the peers the glue knows.
#[derive(Clone, Debug)]
pub struct View {
    pub phase: Phase,
    /// `idle`, `claiming`, `joining`, `active`, `failed`, `removed` or `left`; `failed` also
    /// when the epoch's keys did not install.
    pub e2ee: &'static str,
    pub epoch: Option<u64>,
    pub link: Link,
    pub mic: bool,
    pub camera: bool,
    /// In a webinar's audience: nothing is sent and no device is opened.
    pub attendee: bool,
    pub rejoining: bool,
    pub failure: Option<&'static str>,
    /// When a Retry can work again, on the driver's clock.
    pub retry_at: Option<Duration>,
    pub unknown_devices: usize,
    /// `(user, device)` of each roster key that changed.
    pub key_changed: Vec<(String, String)>,
}

pub fn phase_name(p: Phase) -> &'static str {
    match p {
        Phase::Idle => "idle",
        Phase::Claiming => "claiming",
        Phase::Joining => "joining",
        Phase::Active => "active",
        Phase::Failed => "failed",
        Phase::Removed => "removed",
        Phase::Left => "left",
    }
}

pub fn failure_name(f: Failure) -> &'static str {
    match f {
        Failure::CreateFailed => "create_failed",
        Failure::WelcomeRefused => "welcome_refused",
        Failure::TooManyRejoins { .. } => "too_many_rejoins",
        Failure::JoinTimedOut => "join_timed_out",
        Failure::Rejected => "rejected",
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Claim,
    KeyPackage,
    Commit,
    Fetch,
    Audience,
}

struct Pending {
    id: u64,
    kind: Kind,
    deadline: Duration,
}

enum Rejoin {
    Idle,
    /// Waiting out the back-off.
    Backoff {
        until: Duration,
    },
    /// The host was asked.
    Asking {
        id: u64,
        deadline: Duration,
    },
}

#[derive(Default)]
struct Notes {
    rejoining: bool,
    failure: Option<&'static str>,
    retry_at: Option<Duration>,
    unknown: usize,
    key_changed: Vec<(String, String)>,
}

/// The most roster key changes kept to tell the host.
const MAX_KEY_CHANGES: usize = 64;

pub struct Driver {
    port: Port,
    left: bool,
    next_id: u64,
    pending: Vec<Pending>,
    /// The engine's deadline.
    wake: Option<Duration>,
    link: Link,
    rejoin: Rejoin,
    rejoins: u32,
    /// When the link counts as stable, while it is up.
    stable_at: Option<Duration>,
    /// The transports of the plan, and the next to try.
    attempts: usize,
    next: usize,
    keys_failed: bool,
    mic: bool,
    camera: bool,
    notes: Notes,
    queue: Vec<Notify>,
}

impl Driver {
    pub fn new(port: Port) -> Self {
        Driver {
            port,
            left: false,
            next_id: 0,
            pending: Vec::new(),
            wake: None,
            link: Link::Connecting,
            rejoin: Rejoin::Idle,
            rejoins: 0,
            stable_at: None,
            attempts: 0,
            next: 0,
            keys_failed: false,
            mic: false,
            camera: false,
            notes: Notes::default(),
            queue: Vec::new(),
        }
    }

    // ----------------------------------------------------------- engine

    /// The roster first, then the start (the engine's contract).
    pub fn start(&mut self, now: Duration, roster: Vec<RosterDevice>) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let mut actions = self.port.handle(now, Host::Roster(roster));
        actions.extend(self.port.begin(now));
        self.run(now, actions)
    }

    /// What the host saw (the roster, a resync). Answers to requests go through
    /// [`Driver::answer`].
    pub fn host(&mut self, now: Duration, h: Host<'_>) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let actions = self.port.handle(now, h);
        self.run(now, actions)
    }

    /// An engine input already made (an event socket frame).
    pub fn input(&mut self, now: Duration, input: Input) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let actions = self.port.input(now, input);
        self.run(now, actions)
    }

    /// The answer of the request `id`. One that is not out any more (it timed out, or the
    /// device left) is for nobody.
    pub fn answer(&mut self, now: Duration, id: u64, status: u16, body: &[u8]) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let Some(i) = self.pending.iter().position(|p| p.id == id) else {
            return Vec::new();
        };
        let kind = self.pending.remove(i).kind;
        self.answered(now, kind, status, body)
    }

    fn answered(&mut self, now: Duration, kind: Kind, status: u16, body: &[u8]) -> Vec<Cmd> {
        let h = match kind {
            Kind::Claim => Host::Claim { status, body },
            Kind::KeyPackage => Host::KeyPackageSent { status, body },
            Kind::Commit => Host::CommitPosted { status, body },
            Kind::Fetch => Host::CommitsAfter { status, body },
            Kind::Audience => Host::Audience { status, body },
        };
        let actions = self.port.handle(now, h);
        self.run(now, actions)
    }

    /// The glue installed (or could not install) the keys of the epoch just entered.
    pub fn keys_installed(&mut self, ok: bool) {
        if self.left || self.keys_failed == !ok {
            return;
        }
        self.keys_failed = !ok;
        self.changed();
    }

    fn run(&mut self, now: Duration, actions: Vec<Action>) -> Vec<Cmd> {
        let mut cmds = Vec::new();
        for a in actions {
            match a {
                Action::Request(r) => {
                    self.next_id += 1;
                    let kind = match &r {
                        Request::ClaimGroup { .. } => Kind::Claim,
                        Request::SendKeyPackage(_) => Kind::KeyPackage,
                        Request::PostCommit(_) => Kind::Commit,
                        Request::FetchCommits { .. } => Kind::Fetch,
                        Request::FetchAudience => Kind::Audience,
                    };
                    self.pending.push(Pending {
                        id: self.next_id,
                        kind,
                        deadline: now.saturating_add(REQUEST_TIMEOUT),
                    });
                    cmds.push(Cmd::Ask {
                        id: self.next_id,
                        req: r,
                    });
                }
                Action::ResetKeys => {
                    self.keys_failed = false;
                    cmds.push(Cmd::ResetKeys);
                }
                Action::StopSending => cmds.push(Cmd::StopSending),
                Action::NewGroup => cmds.push(Cmd::NewGroup),
                Action::InstallKeys(k) => cmds.push(Cmd::InstallKeys(k)),
                Action::Wake(d) => self.wake = d,
                Action::Notice(n) => self.notice(n),
            }
        }
        if self.port.phase() == Phase::Active {
            self.notes.rejoining = false;
            self.notes.failure = None;
            self.notes.retry_at = None;
        }
        self.changed();
        cmds
    }

    fn notice(&mut self, n: Notice) {
        match n {
            Notice::Rejoining => self.notes.rejoining = true,
            Notice::UnknownDevices(u) => self.notes.unknown = u.len(),
            Notice::DeviceKeyChanged { user, device } => {
                if self.notes.key_changed.len() < MAX_KEY_CHANGES {
                    self.notes.key_changed.push((user, device));
                }
            }
            Notice::Removed => {}
            Notice::Failed(f) => {
                self.notes.failure = Some(failure_name(f));
                self.notes.retry_at = match f {
                    Failure::TooManyRejoins { retry_at } => Some(retry_at),
                    _ => None,
                };
            }
        }
    }

    // ------------------------------------------------------------ timer

    /// When the one timer must fire next, on the clock the events carry.
    pub fn next_wake(&self) -> Option<Duration> {
        if self.left {
            return None;
        }
        let rejoin = match self.rejoin {
            Rejoin::Idle => None,
            Rejoin::Backoff { until } => Some(until),
            Rejoin::Asking { deadline, .. } => Some(deadline),
        };
        let stable = self.stable_at.filter(|_| self.link == Link::Up);
        self.pending
            .iter()
            .map(|p| p.deadline)
            .chain(self.wake)
            .chain(rejoin)
            .chain(stable)
            .min()
    }

    /// The timer fired: whatever is due at `now`.
    pub fn on_wake(&mut self, now: Duration) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let mut cmds = Vec::new();
        // Requests the host never answered fail as a dropped connection.
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.deadline <= now);
        self.pending = rest;
        for p in due {
            cmds.extend(self.answered(now, p.kind, 0, &[]));
        }
        if self.wake.is_some_and(|w| w <= now) {
            self.wake = None;
            cmds.extend(self.host(now, Host::Wake));
        }
        match self.rejoin {
            Rejoin::Backoff { until } if until <= now => {
                self.rejoin = Rejoin::Idle;
                cmds.extend(self.ask_rejoin(now));
            }
            Rejoin::Asking { deadline, .. } if deadline <= now => {
                self.rejoin = Rejoin::Idle;
                self.link = Link::Failed;
                self.changed();
            }
            _ => {}
        }
        if self.link == Link::Up && self.stable_at.is_some_and(|t| t <= now) {
            self.stable_at = None;
            self.rejoins = 0;
        }
        cmds
    }

    // ------------------------------------------------------------ media

    /// The media starts over a plan of `attempts` transports.
    pub fn start_media(&mut self, now: Duration, attempts: usize) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        self.attempts = attempts;
        self.next = 0;
        self.link = Link::Connecting;
        self.stable_at = None;
        self.changed();
        self.try_next(now)
    }

    /// The next transport, or fresh tickets when none is left.
    fn try_next(&mut self, now: Duration) -> Vec<Cmd> {
        if self.next < self.attempts {
            let i = self.next;
            self.next += 1;
            self.link = Link::Connecting;
            self.changed();
            return vec![Cmd::TryTransport(i)];
        }
        self.link = Link::Lost;
        self.changed();
        let mut cmds = vec![Cmd::DropMedia];
        cmds.extend(self.begin_rejoin(now));
        cmds
    }

    /// The media connected.
    pub fn connected(&mut self, now: Duration) -> Vec<Cmd> {
        if self.left || self.link != Link::Connecting {
            return Vec::new();
        }
        self.link = Link::Up;
        self.stable_at = Some(now.saturating_add(STABLE_UP));
        self.changed();
        vec![Cmd::MediaUp]
    }

    /// The media dropped, or a transport did not connect (or answer in time): the next
    /// transport while connecting, fresh tickets from the host after a drop.
    pub fn lost(&mut self, now: Duration) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        match self.link {
            Link::Connecting => self.try_next(now),
            Link::Up => {
                // A stable period that passed with its wake still pending (throttled
                // timers) counts as reached.
                if self.stable_at.is_some_and(|t| t <= now) {
                    self.rejoins = 0;
                }
                self.link = Link::Lost;
                self.stable_at = None;
                self.changed();
                let mut cmds = vec![Cmd::DropMedia];
                cmds.extend(self.begin_rejoin(now));
                cmds
            }
            Link::Lost | Link::Failed => Vec::new(),
        }
    }

    fn begin_rejoin(&mut self, now: Duration) -> Vec<Cmd> {
        if !matches!(self.rejoin, Rejoin::Idle) {
            return Vec::new();
        }
        if self.rejoins >= MAX_REJOINS {
            self.link = Link::Failed;
            self.changed();
            return Vec::new();
        }
        self.rejoins += 1;
        self.link = Link::Lost;
        let wait = rejoin_backoff(self.rejoins);
        if wait.is_zero() {
            return self.ask_rejoin(now);
        }
        self.rejoin = Rejoin::Backoff {
            until: now.saturating_add(wait),
        };
        self.changed();
        Vec::new()
    }

    fn ask_rejoin(&mut self, now: Duration) -> Vec<Cmd> {
        self.next_id += 1;
        let id = self.next_id;
        self.rejoin = Rejoin::Asking {
            id,
            deadline: now.saturating_add(REJOIN_TIMEOUT),
        };
        self.changed();
        vec![Cmd::AskRejoin { id }]
    }

    /// The host answered a rejoin: `Some(n)` transports in the new plan, `None` for no answer.
    pub fn rejoin_answer(&mut self, now: Duration, id: u64, attempts: Option<usize>) -> Vec<Cmd> {
        if self.left || !matches!(self.rejoin, Rejoin::Asking { id: i, .. } if i == id) {
            return Vec::new();
        }
        self.rejoin = Rejoin::Idle;
        match attempts {
            Some(n) => self.start_media(now, n),
            None => {
                self.link = Link::Failed;
                self.changed();
                Vec::new()
            }
        }
    }

    // ------------------------------------------------------------ retry

    /// A person's Retry, sent to what failed: the media when its link failed, the engine when
    /// it is failed or removed, or active with keys that did not install. A healthy call has nothing to retry.
    pub fn retry(&mut self, now: Duration) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let mut cmds = Vec::new();
        if self.link == Link::Failed {
            self.rejoins = 0;
            self.rejoin = Rejoin::Idle;
            cmds.extend(self.begin_rejoin(now));
        }
        if self.keys_failed && self.port.phase() == Phase::Active {
            // The keys are not kept to install again: join the group again for a new
            // Welcome, which resets the keys and clears the failure.
            cmds.extend(self.host(now, Host::Retry));
        } else if matches!(self.port.phase(), Phase::Failed | Phase::Removed) {
            cmds.extend(self.host(now, Host::Retry));
        }
        cmds
    }

    // ------------------------------------------------------------- seat

    /// The person's role in the webinar changed. The microphone and the camera go off with
    /// it, whichever way it went: a promotion never opens a device by itself.
    pub fn set_seat(&mut self, now: Duration, seat: Seat) -> Vec<Cmd> {
        if self.left || self.port.seat().is_none_or(|old| old == seat) {
            return Vec::new();
        }
        self.mic = false;
        self.camera = false;
        self.notify(Notify::Media);
        self.changed();
        let mut cmds = vec![Cmd::Seat(seat)];
        cmds.extend(self.host(now, Host::Seat(seat)));
        cmds
    }

    /// An attendee opens no device: both stay off and the host is told.
    fn refused_in_audience(&mut self, on: bool) -> bool {
        if !on || self.port.seat() != Some(Seat::Audience) {
            return false;
        }
        self.notify(Notify::Media);
        self.changed();
        true
    }

    // ------------------------------------------------- microphone, camera

    /// `false` after a leave, and when an attendee asks to turn it on.
    pub fn set_mic(&mut self, on: bool) -> bool {
        if self.left || self.refused_in_audience(on) {
            return false;
        }
        self.mic = on;
        self.changed();
        true
    }

    /// `false` after a leave, and when an attendee asks to turn it on.
    pub fn set_camera(&mut self, on: bool) -> bool {
        if self.left || self.refused_in_audience(on) {
            return false;
        }
        self.camera = on;
        self.changed();
        true
    }

    /// The page refused the devices: both are off, and the host is told.
    pub fn media_refused(&mut self) {
        if self.left {
            return;
        }
        self.mic = false;
        self.camera = false;
        self.notify(Notify::Media);
        self.changed();
    }

    // ------------------------------------------------------------ leave

    /// Leaves: the engine drops the keys and ends, no request is made any more.
    pub fn leave(&mut self, now: Duration) -> Vec<Cmd> {
        if self.left {
            return Vec::new();
        }
        let actions = self.port.handle(now, Host::Leave);
        let cmds = actions
            .into_iter()
            .filter(|a| matches!(a, Action::ResetKeys))
            .map(|_| Cmd::ResetKeys)
            .collect();
        self.left = true;
        self.pending.clear();
        self.wake = None;
        self.rejoin = Rejoin::Idle;
        self.stable_at = None;
        self.keys_failed = false;
        self.mic = false;
        self.camera = false;
        // The last state ("left") is the one notification a left driver still has.
        self.queue = vec![Notify::State];
        cmds
    }

    pub fn is_left(&self) -> bool {
        self.left
    }

    // ------------------------------------------------------------ state

    pub fn view(&self) -> View {
        let phase = self.port.phase();
        let failed_phase = phase == Phase::Failed;
        let keys = self.keys_failed && phase == Phase::Active;
        View {
            phase,
            e2ee: if keys { "failed" } else { phase_name(phase) },
            epoch: self.port.epoch(),
            link: self.link,
            mic: self.mic,
            camera: self.camera,
            attendee: self.port.seat() == Some(Seat::Audience),
            rejoining: self.notes.rejoining && phase != Phase::Active,
            failure: if keys {
                Some("keys_not_installed")
            } else {
                self.notes.failure.filter(|_| failed_phase)
            },
            retry_at: self.notes.retry_at.filter(|_| failed_phase),
            unknown_devices: self.notes.unknown,
            key_changed: self.notes.key_changed.clone(),
        }
    }

    pub fn safety_code(&self) -> Option<SafetyCode> {
        self.port.safety_code()
    }

    // ---------------------------------------------------- notifications

    /// Something the host sees changed (also for what only the glue knows: the peers).
    pub fn changed(&mut self) {
        self.notify(Notify::State);
    }

    fn notify(&mut self, n: Notify) {
        if !self.left && !self.queue.contains(&n) {
            self.queue.push(n);
        }
    }

    pub fn has_notifications(&self) -> bool {
        !self.queue.is_empty()
    }

    /// What the host is to be told, in order, each once; the glue calls the host after the
    /// current handler returned, holding no borrow of the driver.
    pub fn take_notifications(&mut self) -> Vec<Notify> {
        std::mem::take(&mut self.queue)
    }
}
