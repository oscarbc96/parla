//! Key distribution on the guest page (design doc
//! `docs/specs/2026-11-27-call-e2ee-design.md`, "D", sections 5.3 to 5.5, 6.3
//! and 7.5; protocol P§9.5.3): the guest's MLS session over its guest socket.
//!
//! - A fresh Ed25519 identity per call ([`GuestE2ee::start`]), in memory only,
//!   credential `guest:<guest_id>`; its key package goes out on the guest
//!   socket once `admitted` says the call is encrypted.
//! - Welcomes and commits from the socket move the group from epoch to epoch;
//!   each epoch's SFrame keys go to the page's [`FrameKeys`] through the
//!   [`KeySource`] seam, which hands back the frames held for them.
//! - A guest never commits (`call_crypto` refuses it, and nothing here asks).
//! - Catch-up: a guest has no commits fetch, so a gap in the epochs, a commit
//!   that does not apply or a reopened socket (frames may have been missed)
//!   makes it join again with a new key package of the same key, as a member
//!   does after `410` (D§6.2); the committer removes its old leaf and adds the
//!   new one. Automatic rejoins are bounded per minute (the server takes five
//!   key packages a minute, D§6.4); Retry is always possible.
//!
//! Plain Rust, tested on the host with a real member device.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use base64ct::{Base64UrlUnpadded, Encoding};
use parla_call_crypto::{
    CallGroup, DeviceKey, EpochKeys, Identity, MlsError, PendingJoin, SUITE_NAME, SafetyCode,
    key_fingerprint,
};
use parla_protocol::{CallE2ee, CallGuestFrame};
use videocall_types::protos::packet_wrapper::PacketWrapper;

use crate::e2ee::{FrameKeys, KeySource};

/// How long after admission the page waits for its first keys before it
/// gives up on the call (it has sent nothing by then).
pub const KEYS_WAIT: Duration = Duration::from_secs(30);
/// Welcomes naming the waiting key package that do not open, taken before the guest stops
/// waiting for one (anyone on the socket can send them).
pub const MAX_BAD_WELCOMES: u8 = 3;
/// Automatic rejoins per [`REJOIN_WINDOW`]; one of the server's five key
/// packages a minute stays for the guest's own Retry.
pub const AUTO_REJOINS: u8 = 4;
/// The window of [`AUTO_REJOINS`].
pub const REJOIN_WINDOW: Duration = Duration::from_secs(60);
/// Commits kept while waiting for a Welcome (the server keeps sixteen).
pub const MAX_BUFFERED: usize = 16;

/// Base64url without padding, as the server writes it.
pub fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

/// Strict base64url without padding.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    Base64UrlUnpadded::decode_vec(s).ok()
}

/// What the `e2ee` object of `admitted` means for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Security {
    /// No group: the call is not end-to-end encrypted.
    Plain,
    /// Encrypted in the group `group_id`.
    Encrypted { group_id: Vec<u8> },
    /// Encrypted in a way this page does not speak (an unknown suite, a
    /// malformed group id): refused, never downgraded (D§11.4).
    Unsupported,
}

/// The page's reading of `admitted.e2ee`.
pub fn security(e2ee: Option<&CallE2ee>) -> Security {
    let Some(e) = e2ee else {
        return Security::Plain;
    };
    if e.suite != SUITE_NAME {
        return Security::Unsupported;
    }
    match unb64(&e.group_id) {
        Some(group_id) if group_id.len() == 16 => Security::Encrypted { group_id },
        _ => Security::Unsupported,
    }
}

/// What the page does after a step of the session.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Send this text frame on the guest socket.
    Send(String),
    /// Held packets whose keys arrived: hand them back to the media client.
    Release(Vec<PacketWrapper>),
    /// The first keys of the call are in.
    Secured,
    /// This guest's leaf was removed from the group; its keys are gone.
    Removed,
}

enum Join {
    /// A key package is out; waiting for its Welcome.
    Pending(Box<PendingJoin>),
    Joined(Box<CallGroup>),
    /// No key package out: it was used up by a Welcome this page refused (for
    /// another call or server), or none could be made. Retry makes one.
    Spent,
    /// Removed from the group; its keys are gone.
    Removed,
}

/// The guest's MLS session for one call.
pub struct GuestE2ee {
    device: DeviceKey,
    identity: Identity,
    call_id: String,
    server_url: String,
    group_id: Vec<u8>,
    join: Join,
    /// Commits that came before the Welcome, as `(epoch, bytes)`.
    buffered: VecDeque<(u64, Vec<u8>)>,
    /// Epochs entered and not yet installed in `keys`.
    epochs: VecDeque<EpochKeys>,
    keys: Rc<FrameKeys>,
    secured: bool,
    /// Times of the automatic rejoins within [`REJOIN_WINDOW`].
    rejoins: VecDeque<Duration>,
    /// Welcomes that named the waiting key package and did not open.
    bad_welcomes: u8,
}

impl GuestE2ee {
    /// A new identity for this call and its first key package, to send on the
    /// guest socket. `server_url` is this server's public URL (the page's
    /// origin and path prefix), checked with the call id in the Welcome.
    pub fn start(
        guest_id: &str,
        call_id: &str,
        server_url: &str,
        group_id: &[u8],
        keys: Rc<FrameKeys>,
    ) -> Result<(Self, Vec<Action>), MlsError> {
        let identity = Identity::guest(guest_id).map_err(MlsError::from)?;
        let device = DeviceKey::generate()?;
        let (pending, kp) = PendingJoin::new(&device, identity.clone())?;
        let session = GuestE2ee {
            device,
            identity,
            call_id: call_id.to_owned(),
            server_url: server_url.to_owned(),
            group_id: group_id.to_vec(),
            join: Join::Pending(Box::new(pending)),
            buffered: VecDeque::new(),
            epochs: VecDeque::new(),
            keys,
            secured: false,
            rejoins: VecDeque::new(),
            bad_welcomes: 0,
        };
        Ok((session, vec![Action::Send(key_package_frame(&kp))]))
    }

    /// The frame keys this session feeds.
    pub fn keys(&self) -> &Rc<FrameKeys> {
        &self.keys
    }

    /// The group this session is for.
    pub fn group_id(&self) -> &[u8] {
        &self.group_id
    }

    /// The fingerprint of this guest's per-call key (D§7.5), which the
    /// admitting member sees beside the guest's name.
    pub fn fingerprint(&self) -> String {
        key_fingerprint(&self.device.public_key())
    }

    /// The current epoch, once joined.
    pub fn epoch(&self) -> Option<u64> {
        match &self.join {
            Join::Joined(g) => Some(g.epoch()),
            _ => None,
        }
    }

    /// The safety code of the current epoch (D§7.4), once joined.
    pub fn safety_code(&self) -> Option<SafetyCode> {
        match &self.join {
            Join::Joined(g) if g.is_active() => Some(g.safety_code()),
            _ => None,
        }
    }

    /// An `e2ee_welcome` frame. Ignored unless a key package is waiting for
    /// it and it opens with that package, for this call, group and server.
    pub fn welcome(&mut self, _epoch: u64, welcome: &str) -> Vec<Action> {
        let Some(bytes) = unb64(welcome) else {
            return vec![];
        };
        let Join::Pending(_) = &self.join else {
            return vec![];
        };
        let Join::Pending(pending) = std::mem::replace(&mut self.join, Join::Spent) else {
            unreachable!("checked above")
        };
        match (*pending).join_as_guest(&bytes, &self.group_id, &self.call_id, &self.server_url) {
            Ok(group) => {
                self.join = Join::Joined(Box::new(group));
                self.rejoins.clear();
                let mut out = self.entered();
                let buffered: Vec<_> = self.buffered.drain(..).collect();
                for (epoch, commit) in buffered {
                    out.extend(self.apply(epoch, commit));
                }
                out
            }
            Err(refused) => {
                // A Welcome for another device leaves this key package waiting.
                // One that named it but did not open (junk anyone can send)
                // leaves it waiting too, up to MAX_BAD_WELCOMES. One that
                // used it up (another call or server) or the last bad one
                // ends the wait: nothing more is sent on the server's word;
                // the page's wait for keys ends the call unless the guest
                // retries.
                if let Some(p) = refused.pending {
                    if refused.named {
                        self.bad_welcomes = self.bad_welcomes.saturating_add(1);
                    }
                    if self.bad_welcomes < MAX_BAD_WELCOMES {
                        self.join = Join::Pending(Box::new(p));
                    }
                }
                vec![]
            }
        }
    }

    /// An `e2ee_commit` frame: `epoch` is the epoch it was made in.
    pub fn commit(&mut self, epoch: u64, commit: &str) -> Vec<Action> {
        let Some(bytes) = unb64(commit) else {
            return vec![];
        };
        self.apply(epoch, bytes)
    }

    fn apply(&mut self, epoch: u64, bytes: Vec<u8>) -> Vec<Action> {
        let group = match &mut self.join {
            Join::Pending(_) => {
                if self.buffered.len() == MAX_BUFFERED {
                    self.buffered.pop_front();
                }
                self.buffered.push_back((epoch, bytes));
                return vec![];
            }
            Join::Spent | Join::Removed => return vec![],
            Join::Joined(g) => g,
        };
        let current = group.epoch();
        if epoch < current {
            // Made before this device's epoch (its own add, a repeat).
            return vec![];
        }
        if epoch > current {
            // A commit was missed and a guest cannot fetch it.
            return self.auto_rejoin();
        }
        match group.process_commit(&bytes) {
            Ok(outcome) if outcome.removed_self => {
                self.join = Join::Removed;
                self.epochs.clear();
                self.keys.clear();
                vec![Action::Removed]
            }
            Ok(_) => self.entered(),
            Err(_) => self.auto_rejoin(),
        }
    }

    /// The guest socket was opened again (fresh tickets): frames may have
    /// been missed while it was closed, so the group is joined again.
    pub fn reconnected(&mut self) -> Vec<Action> {
        self.auto_rejoin()
    }

    /// The guest pressed Retry: join the group again now.
    pub fn retry(&mut self) -> Vec<Action> {
        if matches!(self.join, Join::Removed) {
            return vec![];
        }
        self.new_key_package()
    }

    fn auto_rejoin(&mut self) -> Vec<Action> {
        if matches!(self.join, Join::Removed) {
            return vec![];
        }
        let now = self.keys.now();
        while self
            .rejoins
            .front()
            .is_some_and(|t| now.saturating_sub(*t) >= REJOIN_WINDOW)
        {
            self.rejoins.pop_front();
        }
        if self.rejoins.len() >= usize::from(AUTO_REJOINS) {
            return vec![];
        }
        self.rejoins.push_back(now);
        self.new_key_package()
    }

    /// Drops the group state (its keys stay in [`FrameKeys`] until the next
    /// epoch, so sending goes on under the old leaf) and sends a new key
    /// package of the same identity key.
    fn new_key_package(&mut self) -> Vec<Action> {
        self.buffered.clear();
        self.bad_welcomes = 0;
        match PendingJoin::new(&self.device, self.identity.clone()) {
            Ok((pending, kp)) => {
                self.join = Join::Pending(Box::new(pending));
                vec![Action::Send(key_package_frame(&kp))]
            }
            Err(_) => {
                self.join = Join::Spent;
                vec![]
            }
        }
    }

    /// The group entered a new epoch: its keys go to the frame keys.
    fn entered(&mut self) -> Vec<Action> {
        let Join::Joined(group) = &self.join else {
            return vec![];
        };
        if let Ok(k) = group.epoch_keys() {
            self.epochs.push_back(k);
        }
        let keys = self.keys.clone();
        let released = keys.refresh(self);
        let mut out = vec![];
        if !released.is_empty() {
            out.push(Action::Release(released));
        }
        if !self.secured && keys.epoch().is_some() {
            self.secured = true;
            out.push(Action::Secured);
        }
        out
    }
}

impl KeySource for GuestE2ee {
    fn next_epoch(&mut self) -> Option<EpochKeys> {
        self.epochs.pop_front()
    }
}

impl std::fmt::Debug for GuestE2ee {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestE2ee")
            .field("epoch", &self.epoch())
            .field("secured", &self.secured)
            .finish_non_exhaustive()
    }
}

fn key_package_frame(kp: &[u8]) -> String {
    serde_json::to_string(&CallGuestFrame::KeyPackage {
        key_package: b64(kp),
    })
    .unwrap_or_default()
}
