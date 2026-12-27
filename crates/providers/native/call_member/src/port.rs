//! The seam to a host that does the IO: what its answers become for the engine and what the
//! engine's effects become for it, with no IO and no clock here. A host (the browser app's page,
//! which keeps the access token to itself) makes the requests the engine names and tells back the
//! HTTP status and body of each, plus the event socket's key frames and the roster; this module
//! maps them with [`crate::wire`], so a host needs neither the engine's types nor `ProviderError`.
//!
//! Effects come out as [`Action`]s in the engine's order, with one rule applied: keys that a
//! later [`Effect::ClearKeys`] in the same batch drops are never handed out, and a clear is
//! always a [`Action::ResetKeys`] before any later [`Action::InstallKeys`]. A driver that applies
//! the actions in order cannot keep keys of an epoch the device left.

use std::time::Duration;

use call_crypto::EpochKeys;

use crate::engine::{
    Config, ConfigError, Effect, Failure, Input, MemberState, OutgoingCommit, Phase, RosterDevice,
    Seat, UnknownLeaf, step,
};
use crate::wire;

/// What the host tells the engine.
#[derive(Debug)]
pub enum Host<'a> {
    /// The answer of the group claim (`POST /e2ee/group`); `status` 0 is no answer.
    Claim { status: u16, body: &'a [u8] },
    /// The answer of a key package post.
    KeyPackageSent { status: u16, body: &'a [u8] },
    /// The answer of a commit post.
    CommitPosted { status: u16, body: &'a [u8] },
    /// The answer of `GET /e2ee/commits?after=`.
    CommitsAfter { status: u16, body: &'a [u8] },
    /// The answer of the attendee list: `200` with a JSON array of user ids (every page), or
    /// the refusal's status and body.
    Audience { status: u16, body: &'a [u8] },
    /// `call_audience`: the webinar's audience changed.
    AudienceChanged,
    /// The person's role in the webinar changed.
    Seat(Seat),
    /// The call's roster.
    Roster(Vec<RosterDevice>),
    /// `call_e2ee_key_package`.
    KeyPackage {
        user: String,
        device: String,
        key_package: Vec<u8>,
        identity_key: Option<Vec<u8>>,
    },
    /// `call_e2ee_commit`.
    Commit { epoch: u64, commit: Vec<u8> },
    /// `call_e2ee_welcome` for this device.
    Welcome { epoch: u64, welcome: Vec<u8> },
    /// `call_e2ee_group`: the call's group was replaced by this one.
    GroupReset { group_id: Vec<u8> },
    /// The event socket came back.
    Resync,
    /// The deadline of the last [`Action::Wake`] passed.
    Wake,
    /// Join again (after a failure, or a person's Retry).
    Retry,
    /// The device left.
    Leave,
}

/// A request the host makes with its own credentials and answers with the matching [`Host`].
#[derive(Debug)]
pub enum Request {
    /// Answer with [`Host::Claim`].
    ClaimGroup {
        group_id: Vec<u8>,
        /// The group a reset claim replaces.
        replaces: Option<Vec<u8>>,
    },
    /// Answer with [`Host::KeyPackageSent`].
    SendKeyPackage(Vec<u8>),
    /// Answer with [`Host::CommitPosted`].
    PostCommit(OutgoingCommit),
    /// Answer with [`Host::CommitsAfter`].
    FetchCommits { after: u64 },
    /// Every page of the webinar's attendees; answer with [`Host::Audience`].
    FetchAudience,
}

/// What the person is told or the call shows.
#[derive(Debug)]
pub enum Notice {
    Rejoining,
    UnknownDevices(Vec<UnknownLeaf>),
    DeviceKeyChanged { user: String, device: String },
    Removed,
    Failed(Failure),
}

/// What the driver does, in order.
#[derive(Debug)]
pub enum Action {
    Request(Request),
    /// The frame keys are no longer valid: `FrameKeys::reset`.
    ResetKeys,
    /// The call's group was replaced: forget the old group's epochs too (`FrameKeys::restart`).
    NewGroup,
    /// The device moved to the audience: `FrameKeys::stop_sending`.
    StopSending,
    /// The keys of the epoch the device just entered: `FrameKeys::install`.
    InstallKeys(Box<EpochKeys>),
    /// Arm the one timer for this deadline (on the clock given to [`Port::handle`]),
    /// replacing any other, or cancel it.
    Wake(Option<Duration>),
    Notice(Notice),
}

/// The input a host message makes; `None` when there is nothing to tell the engine (an accepted
/// key package, [`Host::Roster`] is an input of its own).
pub fn input_of_host(h: &Host<'_>) -> Option<Input> {
    Some(match h {
        Host::Claim { status, body } => wire::claim_result(*status, body),
        Host::KeyPackageSent { status, body } => return wire::key_package_result(*status, body),
        Host::CommitPosted { status, body } => wire::commit_result(*status, body),
        Host::CommitsAfter { status, body } => wire::fetch_result(*status, body),
        Host::Audience { status, body } => wire::audience_result(*status, body),
        Host::AudienceChanged => Input::AudienceChanged,
        Host::Seat(seat) => Input::Seat(*seat),
        Host::Roster(r) => Input::Roster(r.clone()),
        Host::KeyPackage {
            user,
            device,
            key_package,
            identity_key,
        } => Input::KeyPackage {
            user: user.clone(),
            device: device.clone(),
            key_package: key_package.clone(),
            identity_key: identity_key.clone(),
        },
        Host::Commit { epoch, commit } => Input::Commit {
            epoch: *epoch,
            commit: commit.clone(),
        },
        Host::Welcome { epoch, welcome } => Input::Welcome {
            epoch: *epoch,
            welcome: welcome.clone(),
        },
        Host::GroupReset { group_id } => Input::GroupReset {
            group_id: group_id.clone(),
        },
        Host::Resync => Input::Resync,
        Host::Wake => Input::Wake,
        Host::Retry => Input::Retry,
        Host::Leave => Input::Leave,
    })
}

/// One member device's engine behind the host seam.
pub struct Port {
    state: MemberState,
}

impl Port {
    pub fn new(cfg: Config) -> Result<Self, ConfigError> {
        Ok(Port {
            state: MemberState::new(cfg)?,
        })
    }

    /// Starts: claims the group or asks to be added.
    pub fn begin(&mut self, now: Duration) -> Vec<Action> {
        Self::actions(step(&mut self.state, now, Input::Begin))
    }

    /// Tells the engine what the host saw.
    pub fn handle(&mut self, now: Duration, h: Host<'_>) -> Vec<Action> {
        match input_of_host(&h) {
            Some(input) => self.input(now, input),
            None => Vec::new(),
        }
    }

    /// Gives the engine an input already made (an event socket frame through
    /// [`wire::input_of`]).
    pub fn input(&mut self, now: Duration, input: Input) -> Vec<Action> {
        Self::actions(step(&mut self.state, now, input))
    }

    /// The safety code of the current epoch, while in the group.
    pub fn safety_code(&self) -> Option<call_crypto::SafetyCode> {
        self.state.safety_code()
    }

    pub fn phase(&self) -> Phase {
        self.state.phase()
    }

    /// This device's seat in a webinar, `None` in a meeting.
    pub fn seat(&self) -> Option<Seat> {
        self.state.seat()
    }

    pub fn epoch(&self) -> Option<u64> {
        self.state.epoch()
    }

    /// The effects as actions, in order. Keys before a [`Effect::ClearKeys`] of the same batch
    /// are dropped (they are invalid by then); the clear itself is kept.
    pub fn actions(effects: Vec<Effect>) -> Vec<Action> {
        let last_clear = effects.iter().rposition(|e| matches!(e, Effect::ClearKeys));
        let mut out = Vec::with_capacity(effects.len());
        for (i, e) in effects.into_iter().enumerate() {
            out.push(match e {
                Effect::ClaimGroup { group_id, replaces } => {
                    Action::Request(Request::ClaimGroup { group_id, replaces })
                }
                Effect::SendKeyPackage(kp) => Action::Request(Request::SendKeyPackage(kp)),
                Effect::PostCommit(c) => Action::Request(Request::PostCommit(c)),
                Effect::FetchCommits { after } => Action::Request(Request::FetchCommits { after }),
                Effect::FetchAudience => Action::Request(Request::FetchAudience),
                Effect::StopSending => Action::StopSending,
                Effect::Keys(k) => {
                    if last_clear.is_some_and(|c| i < c) {
                        continue;
                    }
                    Action::InstallKeys(k)
                }
                Effect::ClearKeys => Action::ResetKeys,
                Effect::NewGroup => Action::NewGroup,
                Effect::UnknownDevices(u) => Action::Notice(Notice::UnknownDevices(u)),
                Effect::Rejoining => Action::Notice(Notice::Rejoining),
                Effect::DeviceKeyChanged { user, device } => {
                    Action::Notice(Notice::DeviceKeyChanged { user, device })
                }
                Effect::Removed => Action::Notice(Notice::Removed),
                Effect::Failed(f) => Action::Notice(Notice::Failed(f)),
                Effect::Wake(d) => Action::Wake(d),
            });
        }
        out
    }
}
