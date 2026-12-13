//! End-to-end encryption of a relay call's media: what a provider's key
//! delivery hands the call engine. Neutral: the provider is an MLS delivery
//! service (RFC 9750) that orders commits and holds no key; the bytes are
//! MLS messages the engine makes and reads, the provider only carries them.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use zeroize::Zeroizing;

use crate::ProviderError;

/// One device of the call's roster as the provider says it: a member's
/// device, or a guest (`user` and `device` both `guest:<id>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRosterDevice {
    pub user: Arc<str>,
    pub device: Arc<str>,
    /// Its Ed25519 call identity key; `None` until it registered one.
    pub identity_key: Option<Vec<u8>>,
}

/// A device's call identity key as this app first saw it (trust on first
/// use). Kept by the app's store; public data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallKeyPin {
    pub user: Arc<str>,
    pub device: Arc<str>,
    pub key: Vec<u8>,
}

/// What the key delivery pushes for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallKeyEvent {
    /// The call's roster changed (or was sent again).
    Roster(Vec<CallRosterDevice>),
    /// A device asks to be added to the group.
    KeyPackage {
        user: Arc<str>,
        device: Arc<str>,
        key_package: Vec<u8>,
        /// The device's call identity key as the provider vouches for it: in
        /// a webinar, an attendee is not on the roster, so this is what its
        /// package is checked against.
        identity_key: Option<Vec<u8>>,
    },
    /// The audience of a webinar changed (an attendee joined or left): a
    /// stage device asks for the attendees again ([`CallKeyDelivery::audience`]).
    Audience,
    /// Another device's accepted commit, made in `epoch`.
    Commit { epoch: u64, commit: Vec<u8> },
    /// A Welcome naming this device.
    Welcome { epoch: u64, welcome: Vec<u8> },
    /// Another device replaced the call's orphaned group with a new one (epoch 0): join it.
    GroupReset { group_id: Vec<u8> },
    /// The provider's event connection came back: frames may have been
    /// missed, so the engine catches up.
    Resync,
}

/// The answer to claiming the group's creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupClaim {
    /// This device creates the group (epoch 0, alone in it).
    Created,
    /// Another device has it, now at `epoch`: send a key package instead.
    Taken { epoch: u64 },
}

/// A commit to post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingCommit {
    /// The epoch it was made in (compared and set by the provider).
    pub epoch: u64,
    pub commit: Vec<u8>,
    pub welcome: Option<Vec<u8>>,
    /// The devices (or guests) the Welcome is for.
    pub welcome_to: Vec<Arc<str>>,
}

/// The provider's answer to a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitAnswer {
    Accepted,
    /// Another commit won this epoch; the group is now at `epoch`.
    Moved {
        epoch: u64,
    },
}

/// Accepted commits after an epoch, oldest first: `(epoch made in, bytes)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitsAfter {
    Commits(Vec<(u64, Vec<u8>)>),
    /// The commits with the call's current group id: a device that missed a group reset
    /// learns the new id from it.
    Page {
        group_id: Vec<u8>,
        commits: Vec<(u64, Vec<u8>)>,
    },
    /// Older than the provider keeps: join the group again.
    Gone,
}

/// Why a key delivery request got no answer the engine can use, as the provider classifies
/// it (the engine backs off, waits or gives up from this, not from a provider error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyFailure {
    /// No answer, a dropped connection or a server error: try again after a back-off.
    Transient,
    /// The provider asked to wait.
    RateLimited { retry_after: Duration },
    /// A refusal that asking again does not change (not a member, no group, too large).
    Permanent,
}

/// The provider's side of a call's key distribution. Futures are `'static`
/// so the engine can run them on its own thread.
pub trait CallKeyDelivery: Send + Sync {
    /// Claims the creation of the group `group_id`. With `replaces` it is a reset claim: a
    /// new group that replaces the call's current one `replaces`, which the provider allows
    /// only when that group is orphaned (no device left in it can add the others); the
    /// answer is [`GroupClaim::Taken`] when it is not.
    fn create_group(
        &self,
        group_id: Vec<u8>,
        replaces: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GroupClaim, KeyFailure>>;
    /// Sends this device's key package to the group's members.
    fn send_key_package(&self, key_package: Vec<u8>) -> BoxFuture<'static, Result<(), KeyFailure>>;
    /// Posts a commit; at most one per epoch is accepted.
    fn send_commit(
        &self,
        commit: OutgoingCommit,
    ) -> BoxFuture<'static, Result<CommitAnswer, KeyFailure>>;
    /// The accepted commits made in `epoch` or later.
    fn commits_after(&self, epoch: u64) -> BoxFuture<'static, Result<CommitsAfter, KeyFailure>>;
    /// The call's key events from now on. Taken once; later calls get an
    /// empty stream.
    fn events(&self) -> BoxStream<'static, CallKeyEvent>;
    /// Who is in a webinar's audience now (user ids, `guest:<id>` for
    /// guests): a stage device keeps their leaves and removes the others'.
    /// Default: unsupported (a meeting has no audience).
    fn audience(&self) -> BoxFuture<'static, Result<Vec<Arc<str>>, ProviderError>> {
        Box::pin(std::future::ready(Err(ProviderError::Unsupported)))
    }
}

/// The `e2ee` part of a relay call join: this device, the group and the
/// delivery. Absent on a provider without end-to-end encryption; the engine
/// then sends and plays nothing (there is no unencrypted mode).
pub struct CallE2eeJoin {
    /// The MLS group's id (the provider's choice, bound to the call).
    pub group_id: Vec<u8>,
    /// The group's epoch at the join.
    pub epoch: u64,
    /// The call binding every member checks on joining: organisation, call
    /// and the server's public address.
    pub org_id: Arc<str>,
    pub server_url: Arc<str>,
    /// This device: the account and the device id.
    pub user_id: Arc<str>,
    pub device_id: Arc<str>,
    /// This device's call identity key (the Ed25519 seed). Secret.
    pub device_key: Zeroizing<[u8; 32]>,
    /// The roster in the join answer.
    pub roster: Vec<CallRosterDevice>,
    /// Keys this app pinned before (filled by the app from its store).
    pub pins: Vec<CallKeyPin>,
    pub delivery: Arc<dyn CallKeyDelivery>,
    /// In a webinar, this device's role at the join (attendees are passive
    /// members); `None` in a meeting.
    pub webinar: Option<crate::CallRole>,
}

impl std::fmt::Debug for CallE2eeJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallE2eeJoin")
            .field("epoch", &self.epoch)
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .field("roster", &self.roster.len())
            .finish_non_exhaustive()
    }
}
