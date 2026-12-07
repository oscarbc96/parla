//! A test call: a hub that plays the server (the MLS delivery service of design doc
//! section 6: it orders commits by epoch compare-and-set, keeps the last few, routes key
//! packages, Welcomes and commits) and drives member engines and a `native_call_guest`
//! guest through it, with a clock the test moves. Frames are sealed and opened through the
//! guest crate's `FrameKeys`, so a member and a guest are checked against each other.

use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use native_call_guest::e2ee::{FrameKeys, Refusal};
use native_call_guest::group::{Action, GuestE2ee, b64, unb64};
use native_call_member::{
    CommitAnswer, CommitsAfter, Config, Effect, Failure, GroupClaim, Input, MemberState,
    OutgoingCommit, Phase, RosterDevice, step,
};
use parla_call_crypto::{CallContext, DeviceKey, RosterLeaf};
use parla_protocol::CallGuestFrame;
use protobuf::{Message, MessageField};
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{AudioMetadata, MediaPacket};
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

pub const GROUP: [u8; 16] = *b"0123456789abcdef";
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

pub struct Member {
    pub user: String,
    pub device: String,
    pub state: MemberState,
    pub keys: Rc<FrameKeys>,
    /// The epochs whose keys the engine handed out, in order.
    pub key_epochs: Vec<u64>,
    pub unknown: Vec<RosterLeaf>,
    pub removed: bool,
    pub failed: Vec<Failure>,
    pub wake: Option<Duration>,
    /// Inputs are dropped and wake-ups never fire: a device that went quiet.
    pub silent: bool,
}

pub struct Guest {
    pub id: String,
    pub session: GuestE2ee,
    pub keys: Rc<FrameKeys>,
    pub secured: bool,
    pub removed: bool,
}

pub struct Hub {
    pub clock: Rc<Cell<Duration>>,
    pub epoch: u64,
    created: bool,
    pub history: Vec<(u64, Vec<u8>)>,
    /// How many accepted commits the "server" keeps.
    pub retain: usize,
    pub roster: Vec<RosterDevice>,
    pub members: Vec<Member>,
    pub guest: Option<Guest>,
    queue: VecDeque<(usize, Input)>,
    /// Commits posted while set wait in `held` until `release`.
    pub hold: bool,
    held: Vec<(usize, OutgoingCommit)>,
    /// A dishonest server keeps sending commits to a removed device.
    pub deliver_to_removed: bool,
    pub posted: Vec<(usize, OutgoingCommit)>,
}

impl Hub {
    pub fn new() -> Self {
        Hub {
            clock: Rc::new(Cell::new(secs(100))),
            epoch: 0,
            created: false,
            history: vec![],
            retain: 16,
            roster: vec![],
            members: vec![],
            guest: None,
            queue: VecDeque::new(),
            hold: false,
            held: vec![],
            deliver_to_removed: false,
            posted: vec![],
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
        let key = DeviceKey::generate().unwrap();
        self.roster.push(RosterDevice {
            user: user.into(),
            device: device.into(),
            identity_key: Some(key.public_key().to_vec()),
        });
        let claim = !self.created && self.members.is_empty();
        let state = MemberState::new(Config {
            device: key,
            user_id: user.into(),
            device_id: device.into(),
            context: context(),
            group_id: GROUP.to_vec(),
            claim_group: claim,
            rekey_every: Some(secs(3600)),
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
            wake: None,
            silent: false,
        });
        let i = self.members.len() - 1;
        self.push_roster();
        self.queue.push_back((i, Input::Begin));
        self.settle();
        i
    }

    pub fn push_roster(&mut self) {
        for i in 0..self.members.len() {
            self.queue
                .push_back((i, Input::Roster(self.roster.clone())));
        }
    }

    /// A guest is admitted: it sends its key package and joins.
    pub fn join_guest(&mut self, id: &str) {
        let keys = self.frame_keys();
        let (session, actions) = GuestE2ee::start(id, CALL, SERVER, &GROUP, keys.clone()).unwrap();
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
                    let (_, key) = parla_call_crypto::CallGroup::validate_key_package(&kp).unwrap();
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

    fn broadcast_key_package(
        &mut self,
        from: Option<usize>,
        user: &str,
        device: &str,
        kp: Vec<u8>,
    ) {
        for j in 0..self.members.len() {
            if Some(j) != from {
                self.queue.push_back((
                    j,
                    Input::KeyPackage {
                        user: user.into(),
                        device: device.into(),
                        key_package: kp.clone(),
                        identity_key: None,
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
        }
    }

    /// Moves the clock, firing the wake-ups that fall due on the way.
    pub fn advance(&mut self, by: Duration) {
        let end = self.now() + by;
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

    fn apply(&mut self, i: usize, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::ClaimGroup { group_id } => {
                    assert_eq!(group_id, GROUP);
                    let answer = if self.created {
                        GroupClaim::Taken { epoch: self.epoch }
                    } else {
                        self.created = true;
                        GroupClaim::Created
                    };
                    self.queue.push_back((i, Input::GroupClaimed(answer)));
                }
                Effect::SendKeyPackage(kp) => {
                    let (user, device) = {
                        let m = &self.members[i];
                        (m.user.clone(), m.device.clone())
                    };
                    self.broadcast_key_package(Some(i), &user, &device, kp);
                }
                Effect::PostCommit(c) => {
                    if self.hold {
                        self.held.push((i, c));
                    } else {
                        self.post(i, c);
                    }
                }
                Effect::FetchCommits { after } => {
                    let kept: Vec<_> = self
                        .history
                        .iter()
                        .rev()
                        .take(self.retain)
                        .rev()
                        .cloned()
                        .collect();
                    let answer = if after >= self.epoch {
                        CommitsAfter::Commits(vec![])
                    } else if kept.first().is_some_and(|c| c.0 <= after) {
                        CommitsAfter::Commits(kept.into_iter().filter(|c| c.0 >= after).collect())
                    } else {
                        CommitsAfter::Gone
                    };
                    self.queue.push_back((i, Input::Commits(answer)));
                }
                Effect::Keys(k) => {
                    let m = &mut self.members[i];
                    m.key_epochs.push(k.epoch());
                    m.keys.install(*k).unwrap();
                }
                Effect::UnknownDevices(leaves) => self.members[i].unknown = leaves,
                Effect::Removed => self.members[i].removed = true,
                Effect::Failed(f) => self.members[i].failed.push(f),
                Effect::Wake(t) => self.members[i].wake = t,
            }
        }
    }

    /// The server's side of `POST /e2ee/commits`.
    fn post(&mut self, from: usize, c: OutgoingCommit) {
        self.posted.push((from, c.clone()));
        if c.epoch != self.epoch {
            self.queue.push_back((
                from,
                Input::CommitAnswer(CommitAnswer::Moved { epoch: self.epoch }),
            ));
            return;
        }
        self.accept(Some(from), c);
    }

    fn accept(&mut self, from: Option<usize>, c: OutgoingCommit) {
        self.epoch += 1;
        self.history.push((c.epoch, c.commit.clone()));
        for j in 0..self.members.len() {
            let named = c.welcome_to.contains(&self.members[j].device);
            if Some(j) != from && !named {
                self.queue.push_back((
                    j,
                    Input::Commit {
                        epoch: c.epoch,
                        commit: c.commit.clone(),
                    },
                ));
            }
            if named {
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
        if let Some(from) = from {
            self.queue
                .push_back((from, Input::CommitAnswer(CommitAnswer::Accepted)));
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
        );
        self.settle();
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

    pub fn retry(&mut self, i: usize) {
        self.queue.push_back((i, Input::Retry));
        self.settle();
    }

    pub fn held_by(&self) -> Vec<usize> {
        self.held.iter().map(|(i, _)| *i).collect()
    }

    /// Tells a device its connection came back: frames may have been missed.
    pub fn resync(&mut self, i: usize) {
        self.queue.push_back((i, Input::Resync));
        self.settle();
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
