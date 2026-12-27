//! A test call: a hub that plays the server (the MLS delivery service of design doc
//! section 6 and `apps/server`'s `e2ee.rs` and `http/calls.rs`) and drives member engines and
//! a `native_call_guest` guest through it, with a clock the test moves. Frames are sealed and
//! opened through the guest crate's `FrameKeys`, so a member and a guest are checked against
//! each other.
//!
//! Where the server decides, the hub decides the same way: the group is created at the first
//! join with a server-chosen id, a commit goes to every roster device but its author (the
//! devices it welcomes included) and then the Welcome to the named ones (unknown names are
//! dropped), a commit is refused for a bad MLS header, an author off the roster or an epoch
//! that moved, key packages are refused off the roster or with a key that is not the
//! registered one and are limited to five, then one per twelve seconds, per device, `410`
//! comes only for an `after` older than the first commit kept, and every answer goes through
//! the same status mapping the drivers use (`native_call_member::wire`). The hub keeps the
//! key packages posted and not yet used (live for a minute) and the author of the last accepted
//! commit, and lets a reset claim (`replaces`) through only when the group is orphaned: the
//! claimant and every other non-guest roster device but that author have a live key package.
//! A reset gives the group a new id at epoch 0, hands the kept key packages to the claimant
//! and tells the others (`call_e2ee_group`). A test can make the
//! server fail (`*_faults`), lose an answer, hold answers back so frames overtake them, or
//! deliver the roster after the key frames.

use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use call_crypto::{CallContext, CallGroup, DeviceKey};
use native_call_guest::e2ee::{FrameKeys, Refusal};
use native_call_guest::group::{Action, GuestE2ee, b64, unb64};
use native_call_member::wire;
use native_call_member::{
    CommitAnswer, Config, Effect, Failure, Input, MemberState, OutgoingCommit, Phase, RosterDevice,
    Seat, UnknownLeaf, step,
};
use protobuf::{Message, MessageField};
use protocol::{CallE2eeCommitEntry, CallE2eeCommits, CallGuestFrame};
use serde_json::json;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{AudioMetadata, MediaPacket};
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

pub const CALL: &str = "ca_1";
pub const SERVER: &str = "https://chat.example.org";
pub const ORG: &str = "org_1";

pub fn context() -> CallContext {
    CallContext {
        org_id: ORG.into(),
        call_id: CALL.into(),
        server_url: SERVER.into(),
    }
}

pub fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// The error body of the server, with the `detail` it carries.
pub fn error_body(code: &str, detail: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "error": { "code": code, "message": "x", "detail": detail } }))
        .unwrap()
}

/// What the server does to a request instead of what it should.
#[derive(Clone, Debug)]
pub enum Fault {
    /// Answers with this status and body.
    Status(u16, Vec<u8>),
    /// Does the work and loses the answer: the driver sees a dropped connection.
    LostAnswer,
}

pub fn status(code: u16) -> Fault {
    Fault::Status(code, Vec::new())
}

pub fn rate_limited(retry_after_s: u64) -> Fault {
    Fault::Status(
        429,
        error_body("rate_limited", json!({ "retry_after_s": retry_after_s })),
    )
}

pub struct Member {
    pub user: String,
    pub device: String,
    pub state: MemberState,
    pub keys: Rc<FrameKeys>,
    /// The epochs whose keys the engine handed out, in order.
    pub key_epochs: Vec<u64>,
    pub unknown: Vec<UnknownLeaf>,
    pub removed: bool,
    pub failed: Vec<Failure>,
    pub rejoining: usize,
    pub key_changed: Vec<(String, String)>,
    pub wake: Option<Duration>,
    /// Inputs are dropped and wake-ups never fire: a device that went quiet.
    pub silent: bool,
    /// The key packages the device sent, newest last.
    pub sent_key_packages: Vec<Vec<u8>>,
    /// The fetches it asked for, as the `after` of each.
    pub fetches: Vec<u64>,
    key_package_tokens_ms: u64,
    key_package_last: Duration,
}

pub struct Guest {
    pub id: String,
    pub session: GuestE2ee,
    pub keys: Rc<FrameKeys>,
    pub secured: bool,
    pub removed: bool,
}

/// A key package the server holds for a device until it is used or a minute passes.
struct Held {
    user: String,
    device: String,
    kp: Vec<u8>,
    at: Duration,
}

/// How long the server keeps a key package.
const KP_TTL: Duration = Duration::from_secs(60);

pub struct Hub {
    pub clock: Rc<Cell<Duration>>,
    pub epoch: u64,
    created: bool,
    creator: Option<usize>,
    /// Chosen by the server at the first join.
    pub group_id: Vec<u8>,
    pub history: Vec<(u64, Vec<u8>)>,
    /// How many accepted commits the "server" keeps.
    pub retain: usize,
    pub roster: Vec<RosterDevice>,
    /// The devices of a webinar's attendees: members of the call that no roster names.
    pub audience: Vec<RosterDevice>,
    /// How many times a stage device asked for the attendee list.
    pub audience_fetches: usize,
    pub audience_faults: VecDeque<Fault>,
    pub members: Vec<Member>,
    pub guest: Option<Guest>,
    queue: VecDeque<(usize, Input)>,
    /// Commits posted while set wait in `held` until `release`.
    pub hold: bool,
    held: Vec<(usize, OutgoingCommit)>,
    /// Answers wait in `held_answers` until `release_answers`: frames overtake them.
    pub hold_answers: bool,
    held_answers: Vec<(usize, Input)>,
    /// Roster updates wait until `deliver_rosters`: key frames overtake them.
    pub roster_late: bool,
    late_rosters: Vec<(usize, Vec<RosterDevice>)>,
    /// A dishonest server keeps sending commits to a removed device.
    pub deliver_to_removed: bool,
    pub posted: Vec<(usize, OutgoingCommit)>,
    pending_kps: Vec<Held>,
    /// The device that posted the last accepted commit (a name, so a rogue roster device
    /// with no engine can be it).
    pub head_author: Option<String>,
    foreign_author: Option<String>,
    /// The answers the server gave to reset claims, by status.
    pub reset_statuses: Vec<u16>,
    /// The server does what a reset claim asks, then its answer is lost: the first claim
    /// only, so the repeat can be answered.
    pub lose_reset_answer: bool,
    pub commit_faults: VecDeque<Fault>,
    pub fetch_faults: VecDeque<Fault>,
    pub key_package_faults: VecDeque<Fault>,
    pub claim_faults: VecDeque<Fault>,
    /// The answers the server gave to commits, by status.
    pub commit_statuses: Vec<u16>,
    /// When each commit was posted.
    pub post_times: Vec<Duration>,
}

/// The server's key package bucket: five, then one in twelve seconds.
const KP_BURST_MS: u64 = 5 * 12_000;
const KP_TOKEN_MS: u64 = 12_000;

impl Hub {
    pub fn new() -> Self {
        let key = DeviceKey::generate().unwrap();
        Hub {
            clock: Rc::new(Cell::new(secs(100))),
            epoch: 0,
            created: false,
            creator: None,
            group_id: key.public_key()[..16].to_vec(),
            history: vec![],
            retain: 16,
            roster: vec![],
            audience: vec![],
            audience_fetches: 0,
            audience_faults: VecDeque::new(),
            members: vec![],
            guest: None,
            queue: VecDeque::new(),
            hold: false,
            held: vec![],
            hold_answers: false,
            held_answers: vec![],
            roster_late: false,
            late_rosters: vec![],
            deliver_to_removed: false,
            posted: vec![],
            pending_kps: vec![],
            head_author: None,
            foreign_author: None,
            reset_statuses: vec![],
            lose_reset_answer: false,
            commit_faults: VecDeque::new(),
            fetch_faults: VecDeque::new(),
            key_package_faults: VecDeque::new(),
            claim_faults: VecDeque::new(),
            commit_statuses: vec![],
            post_times: vec![],
        }
    }

    pub fn now(&self) -> Duration {
        self.clock.get()
    }

    fn frame_keys(&self) -> Rc<FrameKeys> {
        let c = self.clock.clone();
        Rc::new(FrameKeys::new(Box::new(move || c.get())))
    }

    /// A member device joins: it is on the roster, then begins. The first claims the group.
    pub fn join(&mut self, user: &str, device: &str) -> usize {
        let claim = !self.created && self.members.is_empty();
        self.join_with(user, device, claim, false)
    }

    /// Like `join`, choosing whether the device claims the group and whether the call is a
    /// webinar.
    pub fn join_with(&mut self, user: &str, device: &str, claim: bool, webinar: bool) -> usize {
        let key = DeviceKey::generate().unwrap();
        self.roster.push(RosterDevice {
            user: user.into(),
            device: device.into(),
            identity_key: Some(key.public_key().to_vec()),
        });
        self.add_member(user, device, key, claim, webinar)
    }

    fn seat_of(&self, user: &str) -> Seat {
        if self.audience.iter().any(|a| a.user == user) {
            Seat::Audience
        } else {
            Seat::Stage
        }
    }

    /// A member joins the webinar as an attendee.
    pub fn join_attendee(&mut self, user: &str, device: &str) -> usize {
        let key = DeviceKey::generate().unwrap();
        self.audience.push(RosterDevice {
            user: user.into(),
            device: device.into(),
            identity_key: Some(key.public_key().to_vec()),
        });
        self.audience_changed();
        self.add_member(user, device, key, false, true)
    }

    /// `call_audience`: the server tells the stage alone.
    pub fn audience_changed(&mut self) {
        for i in 0..self.members.len() {
            if self.on_stage(i) {
                self.queue.push_back((i, Input::AudienceChanged));
            }
        }
    }

    /// The host moves a member between the audience and the stage.
    pub fn set_seat(&mut self, i: usize, seat: Seat) {
        let device = self.members[i].device.clone();
        let (from, to) = match seat {
            Seat::Stage => (&mut self.audience, &mut self.roster),
            Seat::Audience => (&mut self.roster, &mut self.audience),
        };
        let at = from.iter().position(|r| r.device == device).unwrap();
        to.push(from.remove(at));
        self.queue.push_back((i, Input::Seat(seat)));
        self.push_roster();
        self.audience_changed();
        self.settle();
    }

    /// An attendee leaves the call.
    pub fn attendee_leaves(&mut self, i: usize) {
        let device = self.members[i].device.clone();
        self.members[i].silent = true;
        self.audience.retain(|r| r.device != device);
        self.audience_changed();
        self.settle();
    }

    fn on_stage(&self, i: usize) -> bool {
        let m = &self.members[i];
        self.roster
            .iter()
            .any(|r| r.device == m.device && r.user == m.user)
    }

    /// A device that is not (yet) on the roster begins: for the tests of a device the server
    /// never admitted.
    pub fn add_member(
        &mut self,
        user: &str,
        device: &str,
        key: DeviceKey,
        claim: bool,
        webinar: bool,
    ) -> usize {
        let state = MemberState::new(Config {
            device: key,
            user_id: user.into(),
            device_id: device.into(),
            context: context(),
            group_id: self.group_id.clone(),
            claim_group: claim,
            rekey_every: Some(secs(3600)),
            webinar: webinar.then_some(self.seat_of(user)),
        })
        .unwrap();
        let keys = self.frame_keys();
        self.members.push(Member {
            user: user.into(),
            device: device.into(),
            state,
            keys,
            key_epochs: vec![],
            unknown: vec![],
            removed: false,
            failed: vec![],
            rejoining: 0,
            key_changed: vec![],
            wake: None,
            silent: false,
            sent_key_packages: vec![],
            fetches: vec![],
            key_package_tokens_ms: KP_BURST_MS,
            key_package_last: self.now(),
        });
        let i = self.members.len() - 1;
        // The server creates the group at the first join, with an id of its own.
        if !self.created {
            self.created = true;
            self.creator = Some(i);
        }
        // The join answer carries the roster; the others hear of it from `call_updated`.
        self.queue
            .push_back((i, Input::Roster(self.roster.clone())));
        self.push_roster_except(i);
        self.queue.push_back((i, Input::Begin));
        self.settle();
        i
    }

    pub fn push_roster(&mut self) {
        self.push_roster_except(usize::MAX);
    }

    fn push_roster_except(&mut self, skip: usize) {
        for i in (0..self.members.len()).filter(|i| *i != skip) {
            if self.roster_late {
                self.late_rosters.push((i, self.roster.clone()));
            } else {
                self.queue
                    .push_back((i, Input::Roster(self.roster.clone())));
            }
        }
    }

    /// Delivers the roster updates held back by `roster_late`.
    pub fn deliver_rosters(&mut self) {
        self.roster_late = false;
        for (i, r) in std::mem::take(&mut self.late_rosters) {
            self.queue.push_back((i, Input::Roster(r)));
        }
        self.settle();
    }

    /// A guest is admitted: it sends its key package and joins.
    pub fn join_guest(&mut self, id: &str) {
        let keys = self.frame_keys();
        let (session, actions) =
            GuestE2ee::start(id, CALL, SERVER, &self.group_id, keys.clone()).unwrap();
        self.guest = Some(Guest {
            id: id.into(),
            session,
            keys,
            secured: false,
            removed: false,
        });
        self.guest_actions(actions);
        self.settle();
    }

    fn guest_actions(&mut self, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Send(text) => {
                    let CallGuestFrame::KeyPackage { key_package } =
                        serde_json::from_str(&text).unwrap()
                    else {
                        panic!("a guest sends only key packages here");
                    };
                    let kp = unb64(&key_package).unwrap();
                    let (_, key) = CallGroup::validate_key_package(&kp).unwrap();
                    let id = self.guest.as_ref().unwrap().id.clone();
                    let device = format!("guest:{id}");
                    self.roster.retain(|r| r.device != device);
                    self.roster.push(RosterDevice {
                        user: device.clone(),
                        device: device.clone(),
                        identity_key: Some(key),
                    });
                    self.push_roster();
                    self.broadcast_key_package(None, &device, &device, kp);
                }
                Action::Release(_) => {}
                Action::Secured => self.guest.as_mut().unwrap().secured = true,
                Action::Removed => self.guest.as_mut().unwrap().removed = true,
            }
        }
    }

    pub fn guest_leaves(&mut self) {
        let g = self.guest.take().unwrap();
        let device = format!("guest:{}", g.id);
        self.roster.retain(|r| r.device != device);
        self.push_roster();
        self.settle();
    }

    pub fn leave(&mut self, i: usize) {
        let m = &mut self.members[i];
        let fx = step(&mut m.state, self.clock.get(), Input::Leave);
        self.apply(i, fx);
        let device = self.members[i].device.clone();
        self.members[i].silent = true;
        self.roster.retain(|r| r.device != device);
        self.push_roster();
        self.settle();
    }

    fn on_roster(&self, i: usize) -> bool {
        let m = &self.members[i];
        self.on_stage(i)
            || self
                .audience
                .iter()
                .any(|r| r.device == m.device && r.user == m.user)
    }

    /// A key package reaches every roster device but its sender (the server's fan-out).
    fn broadcast_key_package(
        &mut self,
        from: Option<usize>,
        user: &str,
        device: &str,
        kp: Vec<u8>,
    ) {
        let at = self.now();
        self.pending_kps.retain(|h| h.device != device);
        self.pending_kps.push(Held {
            user: user.into(),
            device: device.into(),
            kp: kp.clone(),
            at,
        });
        // An attendee's goes to the stage alone, with the key the server vouches for.
        let vouched = self
            .audience
            .iter()
            .find(|r| r.device == device)
            .and_then(|r| r.identity_key.clone());
        for j in 0..self.members.len() {
            let to = if vouched.is_some() {
                self.on_stage(j)
            } else {
                self.on_roster(j)
            };
            if Some(j) != from && to {
                self.queue.push_back((
                    j,
                    Input::KeyPackage {
                        user: user.into(),
                        device: device.into(),
                        key_package: kp.clone(),
                        identity_key: vouched.clone(),
                    },
                ));
            }
        }
    }

    /// Delivers everything queued, until nothing is left.
    pub fn settle(&mut self) {
        let mut guard = 0;
        while let Some((i, input)) = self.queue.pop_front() {
            guard += 1;
            assert!(guard < 5_000, "the call does not settle");
            let m = &mut self.members[i];
            let removed_and_cut_off = m.removed && !self.deliver_to_removed;
            if m.silent || removed_and_cut_off {
                continue;
            }
            let fx = step(&mut m.state, self.clock.get(), input);
            self.apply(i, fx);
            // The driver contract: only a device in the group holds frame keys.
            let m = &self.members[i];
            if m.state.phase() != Phase::Active {
                assert_eq!(
                    m.keys.epoch(),
                    None,
                    "{}/{} is {:?} but still holds frame keys",
                    m.user,
                    m.device,
                    m.state.phase()
                );
            }
        }
    }

    /// Moves the clock, firing the wake-ups that fall due on the way.
    pub fn advance(&mut self, by: Duration) {
        let end = self.now() + by;
        let mut fired = 0;
        loop {
            let next = self
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| !m.silent)
                .filter_map(|(i, m)| m.wake.map(|w| (w, i)))
                .min();
            match next {
                Some((w, i)) if w <= end => {
                    fired += 1;
                    assert!(fired < 2_000, "wake-ups do not stop: a hot loop");
                    self.clock.set(w.max(self.now()));
                    self.members[i].wake = None;
                    self.queue.push_back((i, Input::Wake));
                    self.settle();
                }
                _ => break,
            }
        }
        self.clock.set(end);
    }

    /// An answer to a request: now, or held back with `hold_answers`.
    fn answer(&mut self, i: usize, input: Input) {
        if self.hold_answers {
            self.held_answers.push((i, input));
        } else {
            self.queue.push_back((i, input));
        }
    }

    /// Delivers the answers held back, after whatever frames came meanwhile.
    pub fn release_answers(&mut self) {
        self.hold_answers = false;
        for (i, input) in std::mem::take(&mut self.held_answers) {
            self.queue.push_back((i, input));
        }
        self.settle();
    }

    /// Delivers the answers held back, last first: a later answer overtakes an earlier one.
    pub fn release_answers_reversed(&mut self) {
        self.hold_answers = false;
        for (i, input) in std::mem::take(&mut self.held_answers).into_iter().rev() {
            self.queue.push_back((i, input));
        }
        self.settle();
    }

    fn apply(&mut self, i: usize, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::ClaimGroup { group_id, replaces } => {
                    if replaces.is_some() {
                        let mut input = self.reset_claim(i, group_id, replaces);
                        if std::mem::take(&mut self.lose_reset_answer) {
                            input =
                                Input::ClaimFailed(native_call_member::RequestFailure::Transient);
                        }
                        self.answer(i, input);
                        continue;
                    }
                    assert_eq!(group_id, self.group_id);
                    let input = match self.claim_faults.pop_front() {
                        Some(Fault::Status(code, body)) => wire::claim_result(code, &body),
                        Some(Fault::LostAnswer) => {
                            Input::ClaimFailed(native_call_member::RequestFailure::Transient)
                        }
                        None if !self.created || self.creator == Some(i) => {
                            self.created = true;
                            self.creator = Some(i);
                            wire::claim_result(204, &[])
                        }
                        None => wire::claim_result(
                            409,
                            &error_body("conflict", json!({ "epoch": self.epoch })),
                        ),
                    };
                    self.answer(i, input);
                }
                Effect::SendKeyPackage(kp) => self.post_key_package(i, kp),
                Effect::PostCommit(c) => {
                    if self.hold {
                        self.held.push((i, c));
                    } else {
                        self.post(i, c);
                    }
                }
                Effect::FetchCommits { after } => {
                    self.members[i].fetches.push(after);
                    let input = self.fetch(i, after);
                    self.answer(i, input);
                }
                Effect::FetchAudience => {
                    self.audience_fetches += 1;
                    let input = match self.audience_faults.pop_front() {
                        Some(Fault::Status(code, body)) => wire::audience_result(code, &body),
                        Some(Fault::LostAnswer) => wire::audience_result(0, &[]),
                        None if !self.on_stage(i) => {
                            wire::audience_result(403, &error_body("forbidden", json!({})))
                        }
                        None => {
                            let users: Vec<&str> =
                                self.audience.iter().map(|a| a.user.as_str()).collect();
                            wire::audience_result(200, &serde_json::to_vec(&users).unwrap())
                        }
                    };
                    self.answer(i, input);
                }
                Effect::StopSending => self.members[i].keys.stop_sending(),
                Effect::Keys(k) => {
                    let m = &mut self.members[i];
                    m.removed = false;
                    m.key_epochs.push(k.epoch());
                    m.keys.install(*k).unwrap();
                }
                Effect::UnknownDevices(leaves) => self.members[i].unknown = leaves,
                Effect::Rejoining => self.members[i].rejoining += 1,
                Effect::DeviceKeyChanged { user, device } => {
                    self.members[i].key_changed.push((user, device))
                }
                Effect::ClearKeys => self.members[i].keys.reset(),
                Effect::NewGroup => self.members[i].keys.restart(),
                Effect::Removed => self.members[i].removed = true,
                Effect::Failed(f) => self.members[i].failed.push(f),
                Effect::Wake(t) => self.members[i].wake = t,
            }
        }
    }

    /// `POST /e2ee/key-packages`.
    fn post_key_package(&mut self, i: usize, kp: Vec<u8>) {
        let (user, device) = {
            let m = &mut self.members[i];
            m.sent_key_packages.push(kp.clone());
            (m.user.clone(), m.device.clone())
        };
        let fault = self.key_package_faults.pop_front();
        match fault {
            Some(Fault::Status(code, body)) => {
                if let Some(input) = wire::key_package_result(code, &body) {
                    self.answer(i, input);
                }
                return;
            }
            Some(Fault::LostAnswer) => {
                self.answer(
                    i,
                    Input::KeyPackageFailed(native_call_member::RequestFailure::Transient),
                );
                return;
            }
            None => {}
        }
        let refuse = |hub: &mut Hub, code: u16, body: Vec<u8>| {
            let input = wire::key_package_result(code, &body).expect("a refusal");
            hub.answer(i, input);
        };
        let Some(entry) = self
            .roster
            .iter()
            .chain(&self.audience)
            .find(|r| r.user == user && r.device == device)
            .cloned()
        else {
            return refuse(self, 403, error_body("forbidden", json!({})));
        };
        let Ok((identity, key)) = CallGroup::validate_key_package(&kp) else {
            return refuse(self, 400, error_body("invalid_request", json!({})));
        };
        if identity.to_string() != format!("{user}/{device}")
            || entry.identity_key.as_deref() != Some(key.as_slice())
        {
            return refuse(self, 400, error_body("invalid_request", json!({})));
        }
        // The bucket: five, then one in twelve seconds.
        let now = self.now();
        {
            let m = &mut self.members[i];
            let gained = now.saturating_sub(m.key_package_last).as_millis() as u64;
            m.key_package_last = m.key_package_last.max(now);
            m.key_package_tokens_ms = (m.key_package_tokens_ms + gained).min(KP_BURST_MS);
            if m.key_package_tokens_ms < KP_TOKEN_MS {
                let wait = (KP_TOKEN_MS - m.key_package_tokens_ms).div_ceil(1000);
                return refuse(
                    self,
                    429,
                    error_body("rate_limited", json!({ "retry_after_s": wait })),
                );
            }
            m.key_package_tokens_ms -= KP_TOKEN_MS;
        }
        if !self.created {
            return refuse(self, 409, error_body("conflict", json!({})));
        }
        self.broadcast_key_package(Some(i), &user, &device, kp);
    }

    /// `GET /e2ee/commits?after=`.
    fn fetch(&mut self, i: usize, after: u64) -> Input {
        match self.fetch_faults.pop_front() {
            Some(Fault::Status(code, body)) => return wire::fetch_result(code, &body),
            Some(Fault::LostAnswer) => {
                return Input::FetchFailed(native_call_member::RequestFailure::Transient);
            }
            None => {}
        }
        if !self.on_roster(i) {
            return wire::fetch_result(403, &error_body("forbidden", json!({})));
        }
        let kept: Vec<_> = self
            .history
            .iter()
            .rev()
            .take(self.retain)
            .rev()
            .cloned()
            .collect();
        if kept.first().is_some_and(|c| after < c.0) {
            return wire::fetch_result(410, &error_body("gone", json!({})));
        }
        let page = CallE2eeCommits {
            group_id: wire::b64(&self.group_id),
            commits: kept
                .into_iter()
                .filter(|c| c.0 >= after)
                .map(|(epoch, bytes)| CallE2eeCommitEntry {
                    epoch,
                    commit: wire::b64(&bytes),
                })
                .collect(),
        };
        wire::fetch_result(200, &serde_json::to_vec(&page).unwrap())
    }

    /// The server's side of `POST /e2ee/commits`.
    fn post(&mut self, from: usize, c: OutgoingCommit) {
        self.posted.push((from, c.clone()));
        self.post_times.push(self.now());
        let fault = self.commit_faults.pop_front();
        if let Some(Fault::Status(code, body)) = &fault {
            self.commit_statuses.push(*code);
            let input = wire::commit_result(*code, body);
            self.answer(from, input);
            return;
        }
        let lost = matches!(fault, Some(Fault::LostAnswer));
        let (code, body) = self.judge(from, &c);
        self.commit_statuses.push(code);
        if code == 204 {
            self.accept(Some(from), c, !lost);
        }
        if !(code == 204 && !lost) {
            let input = if lost && code == 204 {
                Input::CommitFailed(native_call_member::RequestFailure::Transient)
            } else {
                wire::commit_result(code, &body)
            };
            self.answer(from, input);
        }
    }

    /// The server's checks, in its order: the MLS header, the author, the epoch.
    fn judge(&self, from: usize, c: &OutgoingCommit) -> (u16, Vec<u8>) {
        let bad = || (400, error_body("invalid_request", json!({})));
        let Some(h) = header(&c.commit) else {
            return bad();
        };
        if h.wire_format != 2 || h.content_type != 3 || h.epoch != c.epoch {
            return bad();
        }
        if h.group_id != self.group_id {
            return bad();
        }
        // An attendee never commits (`e2ee.rs`, `Error::Attendee`).
        if !self.on_stage(from) {
            return (403, error_body("forbidden", json!({})));
        }
        if c.epoch != self.epoch {
            return (409, error_body("conflict", json!({ "epoch": self.epoch })));
        }
        (204, vec![])
    }

    fn accept(&mut self, from: Option<usize>, c: OutgoingCommit, answer: bool) {
        self.epoch += 1;
        self.history.push((c.epoch, c.commit.clone()));
        self.head_author = match from {
            Some(i) => Some(self.members[i].device.clone()),
            None => self.foreign_author.take(),
        };
        // A key package a Welcome used is spent.
        self.pending_kps
            .retain(|h| !c.welcome_to.contains(&h.device));
        // Every roster device but the author gets the commit, the welcomed ones too, then
        // the Welcome to those named that are on the roster.
        for j in 0..self.members.len() {
            if Some(j) == from {
                continue;
            }
            if self.on_roster(j) || self.deliver_to_removed {
                self.queue.push_back((
                    j,
                    Input::Commit {
                        epoch: c.epoch,
                        commit: c.commit.clone(),
                    },
                ));
            }
        }
        for j in 0..self.members.len() {
            let named = c.welcome_to.contains(&self.members[j].device);
            if named && self.on_roster(j) {
                self.queue.push_back((
                    j,
                    Input::Welcome {
                        epoch: c.epoch,
                        welcome: c.welcome.clone().unwrap(),
                    },
                ));
            }
        }
        if let Some(g) = &mut self.guest {
            let named = c.welcome_to.contains(&format!("guest:{}", g.id));
            let actions = if named {
                g.session
                    .welcome(c.epoch, &b64(c.welcome.as_ref().unwrap()))
            } else {
                g.session.commit(c.epoch, &b64(&c.commit))
            };
            self.guest_actions(actions);
        }
        if let (Some(from), true) = (from, answer) {
            self.answer(from, Input::CommitAnswer(CommitAnswer::Accepted));
        }
    }

    /// A commit the engines did not make (a device acting on its own), accepted in order.
    pub fn accept_foreign(&mut self, commit: Vec<u8>, epoch: u64) {
        self.accept(
            None,
            OutgoingCommit {
                epoch,
                commit,
                welcome: None,
                welcome_to: vec![],
            },
            false,
        );
        self.settle();
    }

    /// Like `accept_foreign`, as posted by the roster device `device` (a rogue one).
    pub fn accept_foreign_by(&mut self, device: &str, commit: Vec<u8>, epoch: u64) {
        self.foreign_author = Some(device.into());
        self.accept_foreign(commit, epoch);
    }

    /// The server's side of a reset claim (`POST /e2ee/group` with `replaces`): the answer
    /// the claimant gets. The claim is idempotent for its creator.
    fn reset_claim(&mut self, i: usize, new: Vec<u8>, replaces: Option<Vec<u8>>) -> Input {
        let moved = |hub: &mut Hub| {
            hub.reset_statuses.push(409);
            wire::claim_result(409, &error_body("conflict", json!({ "epoch": hub.epoch })))
        };
        match self.claim_faults.pop_front() {
            Some(Fault::Status(code, body)) => return wire::claim_result(code, &body),
            Some(Fault::LostAnswer) => {
                return Input::ClaimFailed(native_call_member::RequestFailure::Transient);
            }
            None => {}
        }
        if self.creator == Some(i) && new == self.group_id && self.epoch == 0 {
            self.reset_statuses.push(204);
            return wire::claim_result(204, &[]);
        }
        if replaces.as_deref() != Some(self.group_id.as_slice()) || new == self.group_id {
            return moved(self);
        }
        let now = self.now();
        let live = |hub: &Hub, device: &str| {
            hub.pending_kps
                .iter()
                .any(|h| h.device == device && now.saturating_sub(h.at) < KP_TTL)
        };
        let me = self.members[i].device.clone();
        let orphaned = self.on_stage(i)
            && live(self, &me)
            && self
                .roster
                .iter()
                .filter(|r| !r.device.starts_with("guest:") && r.device != me)
                .filter(|r| self.head_author.as_deref() != Some(r.device.as_str()))
                .all(|r| live(self, &r.device));
        if !orphaned {
            return moved(self);
        }
        self.reset_statuses.push(204);
        self.group_id = new.clone();
        self.epoch = 0;
        self.history.clear();
        self.creator = Some(i);
        self.head_author = None;
        // The claimant's own key package and the guests' go; the members' stay and reach the
        // claimant, then the others hear of the new id.
        self.pending_kps
            .retain(|h| h.device != me && !h.device.starts_with("guest:"));
        let kept: Vec<_> = self
            .pending_kps
            .iter()
            .map(|h| (h.user.clone(), h.device.clone(), h.kp.clone()))
            .collect();
        for (user, device, kp) in kept {
            let identity_key = self
                .audience
                .iter()
                .find(|r| r.device == device)
                .and_then(|r| r.identity_key.clone());
            self.queue.push_back((
                i,
                Input::KeyPackage {
                    user,
                    device,
                    key_package: kp,
                    identity_key,
                },
            ));
        }
        for j in 0..self.members.len() {
            if j != i && self.on_roster(j) {
                self.queue.push_back((
                    j,
                    Input::GroupReset {
                        group_id: new.clone(),
                    },
                ));
            }
        }
        wire::claim_result(204, &[])
    }

    /// Posts the commits held back, in the given order of their authors.
    pub fn release(&mut self, order: &[usize]) {
        self.hold = false;
        let held = std::mem::take(&mut self.held);
        for who in order {
            for (i, c) in held.iter().filter(|(i, _)| i == who) {
                self.post(*i, c.clone());
            }
        }
        self.settle();
    }

    /// A commit reaches one device by itself.
    pub fn deliver(&mut self, i: usize, epoch: u64, commit: Vec<u8>) {
        self.queue.push_back((i, Input::Commit { epoch, commit }));
        self.settle();
    }

    pub fn deliver_key_package(
        &mut self,
        i: usize,
        user: &str,
        device: &str,
        key_package: Vec<u8>,
        identity_key: Option<Vec<u8>>,
    ) {
        self.queue.push_back((
            i,
            Input::KeyPackage {
                user: user.into(),
                device: device.into(),
                key_package,
                identity_key,
            },
        ));
        self.settle();
    }

    pub fn deliver_welcome(&mut self, i: usize, epoch: u64, welcome: Vec<u8>) {
        self.queue.push_back((i, Input::Welcome { epoch, welcome }));
        self.settle();
    }

    /// Any input to one device, delivered now.
    pub fn send(&mut self, i: usize, input: Input) {
        self.queue.push_back((i, input));
        self.settle();
    }

    pub fn retry(&mut self, i: usize) {
        self.send(i, Input::Retry);
    }

    pub fn held_by(&self) -> Vec<usize> {
        self.held.iter().map(|(i, _)| *i).collect()
    }

    /// Tells a device its connection came back: frames may have been missed.
    pub fn resync(&mut self, i: usize) {
        self.send(i, Input::Resync);
    }

    /// Every device that holds keys: members still in the group and the guest, if secured.
    fn holders(&self) -> Vec<(String, Vec<u8>, Rc<FrameKeys>)> {
        let mut out = vec![];
        for m in &self.members {
            if !m.silent && !m.removed && m.state.phase() == Phase::Active {
                out.push((
                    format!("{}/{}", m.user, m.device),
                    m.user.as_bytes().to_vec(),
                    m.keys.clone(),
                ));
            }
        }
        if let Some(g) = &self.guest
            && g.secured
            && !g.removed
        {
            out.push((
                format!("guest {}", g.id),
                format!("guest:{}", g.id).into_bytes(),
                g.keys.clone(),
            ));
        }
        out
    }

    /// Every holder seals a frame and every other holder opens it: the keys delivered to
    /// each participant match. Returns how many holders there were.
    pub fn assert_keys_match(&self) -> usize {
        let holders = self.holders();
        for (name, sender, from) in &holders {
            let (w, m) = sealed(from, sender, 1);
            for (other, _, to) in &holders {
                if other == name {
                    continue;
                }
                assert_eq!(
                    to.open(&w, &m)
                        .unwrap_or_else(|e| panic!("{other} opens {name}: {e:?}")),
                    b"opus frame",
                    "{other} opens {name}"
                );
            }
        }
        holders.len()
    }

    /// Every device in the group is in the same epoch, with the same safety code.
    pub fn assert_one_epoch(&self) -> u64 {
        let mut epochs = BTreeSet::new();
        let mut codes = BTreeSet::new();
        for m in &self.members {
            if m.silent || m.removed || m.state.phase() != Phase::Active {
                continue;
            }
            epochs.insert(m.state.epoch().unwrap());
            codes.insert(m.state.safety_code().unwrap().digits);
        }
        if let Some(g) = &self.guest
            && g.secured
            && !g.removed
        {
            epochs.insert(g.session.epoch().unwrap());
            codes.insert(g.session.safety_code().unwrap().digits);
        }
        assert_eq!(epochs.len(), 1, "epochs {epochs:?}");
        assert_eq!(codes.len(), 1, "safety codes {codes:?}");
        epochs.into_iter().next().unwrap()
    }
}

/// The clear part of an MLS private message, as the server parses it.
pub struct Header {
    pub wire_format: u16,
    pub group_id: Vec<u8>,
    pub epoch: u64,
    pub content_type: u8,
}

fn varint(buf: &[u8], at: &mut usize) -> Option<usize> {
    let first = *buf.get(*at)?;
    let (len, mut v) = match first >> 6 {
        0 => (1, usize::from(first & 0x3f)),
        1 => (2, usize::from(first & 0x3f)),
        2 => (4, usize::from(first & 0x3f)),
        _ => return None,
    };
    for b in buf.get(*at + 1..*at + len)? {
        v = (v << 8) | usize::from(*b);
    }
    *at += len;
    Some(v)
}

/// The server's `parse_message_header`: version 1, a private message, group id, epoch, type.
pub fn header(raw: &[u8]) -> Option<Header> {
    let u16_at = |at: usize| Some(u16::from_be_bytes(raw.get(at..at + 2)?.try_into().ok()?));
    if u16_at(0)? != 1 {
        return None;
    }
    let wire_format = u16_at(2)?;
    let mut at = 4;
    let n = varint(raw, &mut at)?;
    let group_id = raw.get(at..at + n)?.to_vec();
    at += n;
    let epoch = u64::from_be_bytes(raw.get(at..at + 8)?.try_into().ok()?);
    let content_type = *raw.get(at + 8)?;
    Some(Header {
        wire_format,
        group_id,
        epoch,
        content_type,
    })
}

pub fn audio(seq: u64, data: &[u8]) -> MediaPacket {
    MediaPacket {
        media_type: MediaType::AUDIO.into(),
        data: data.to_vec(),
        frame_type: "key".into(),
        timestamp: seq as f64 * 20.0,
        duration: 20.0,
        audio_metadata: MessageField::some(AudioMetadata {
            audio_format: "opus".into(),
            audio_number_of_channels: 1,
            audio_number_of_frames: 960,
            audio_sample_rate: 48_000.0,
            sequence: seq,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A packet sealed by `from` (stamped `sender`), as the relay forwards it.
pub fn sealed(from: &FrameKeys, sender: &[u8], seq: u64) -> (PacketWrapper, MediaPacket) {
    let mut m = audio(seq, b"opus frame");
    m.data = from.seal(sender, &m).expect("sealed");
    let w = PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: sender.to_vec(),
        data: m.write_to_bytes().unwrap(),
        session_id: 7,
        ..Default::default()
    };
    (w, m)
}

/// Whether `to` can open what `from` sealed.
pub fn opens(from: &FrameKeys, sender: &[u8], to: &FrameKeys, seq: u64) -> Result<(), Refusal> {
    let (w, m) = sealed(from, sender, seq);
    to.open(&w, &m).map(|_| ())
}
