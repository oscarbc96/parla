//! Errors. None of them carries key material or plaintext.

use thiserror::Error;

/// An SFrame operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FrameError {
    /// The header or the frame does not parse.
    #[error("malformed SFrame frame")]
    Malformed,
    /// A key of the wrong length for the suite.
    #[error("wrong key length for the SFrame suite")]
    KeyLength,
    /// The tag did not verify.
    #[error("SFrame authentication failed")]
    Auth,
}

/// The clear fields do not fit the `parla-m1` encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MetadataError {
    /// `audio_format` is longer than 32 bytes.
    #[error("audio format longer than 32 bytes")]
    AudioFormatTooLong,
    /// The sender `user_id` is longer than 128 bytes.
    #[error("user id longer than 128 bytes")]
    UserIdTooLong,
}

/// A KID does not fit or does not parse in the layout of design doc section 4.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum KidError {
    /// The leaf index needs more than the epoch's index bits.
    #[error("leaf index does not fit the index bits")]
    LeafTooLarge,
    /// The context bits name no stream.
    #[error("unknown stream in KID")]
    UnknownStream,
    /// More index bits than a KID can hold.
    #[error("too many index bits")]
    IndexBits,
}

/// Building an epoch's keys failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum KeyError {
    /// The base key has the wrong length.
    #[error("wrong base key length")]
    KeyLength,
    /// This device's own leaf is not in the epoch's roster.
    #[error("own leaf not in the epoch")]
    OwnLeafMissing,
    /// More leaves than the layout supports.
    #[error("too many leaves")]
    TooManyLeaves,
    /// An epoch not newer than the current one.
    #[error("epoch is not newer than the current one")]
    StaleEpoch,
}

/// Sealing a frame failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SealError {
    /// The KID's counter reached 2^48 (design doc section 4.5); the epoch must change.
    #[error("counter exhausted for this key")]
    CounterExhausted,
    /// The clear fields name another sender than this key's owner.
    #[error("clear fields name another sender")]
    WrongSender,
    /// The clear fields' media type is not this key's stream.
    #[error("media type does not match the key's stream")]
    WrongStream,
    /// The clear fields do not encode.
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    /// The AEAD failed.
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// Opening a frame failed; the frame is dropped. Only [`OpenError::NoKey`] is worth
/// holding the frame for (design doc section 5.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OpenError {
    /// Not an SFrame frame, or cut short.
    #[error("malformed frame")]
    Malformed,
    /// No epoch key for the KID's epoch bits: not arrived yet, or expired.
    #[error("no key for the frame's epoch")]
    NoKey,
    /// The KID names no member of the epoch.
    #[error("unknown sender leaf")]
    UnknownSender,
    /// The KID's member is not the stamped sender (design doc section 4.3).
    #[error("KID does not belong to the stamped sender")]
    SenderMismatch,
    /// The KID's stream is not the packet's media type.
    #[error("KID stream does not match the media type")]
    StreamMismatch,
    /// A KID of this device: own keys are encrypt-only.
    #[error("frame under this device's own key")]
    OwnKey,
    /// The counter was seen before or is older than the replay window.
    #[error("replayed frame")]
    Replayed,
    /// The tag did not verify.
    #[error("authentication failed")]
    Auth,
    /// The clear fields do not encode.
    #[error(transparent)]
    Metadata(#[from] MetadataError),
}

/// An MLS operation failed. The message is the library's error, which carries no secret.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MlsError {
    /// A message, key package or Welcome does not parse or verify.
    #[error("invalid MLS input: {0}")]
    Invalid(String),
    /// The group is for another call, group id or suite.
    #[error("wrong group: {0}")]
    WrongGroup(&'static str),
    /// A credential is not a Parla identity.
    #[error(transparent)]
    Identity(#[from] IdentityError),
    /// Guests never commit (design doc section 5.3), and commits from guest leaves are
    /// refused.
    #[error("guests do not commit")]
    GuestCommit,
    /// The operation needs a pending commit, or one is already pending.
    #[error("pending commit state: {0}")]
    PendingCommit(&'static str),
    /// This device is no longer in the group.
    #[error("not an active member of the group")]
    Inactive,
    /// The library failed.
    #[error("MLS library error: {0}")]
    Library(String),
}

/// An MLS credential identity is not `<user_id>/<device_id>` or `guest:<guest_id>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum IdentityError {
    /// Not one of the two forms of design doc section 5.2.
    #[error("invalid call identity")]
    Invalid,
}

/// A safety code needs at least 5 bytes of epoch authenticator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("epoch authenticator too short")]
pub struct SafetyCodeError;
