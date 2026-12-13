//! End-to-end encryption of Parla call media (design doc
//! `docs/specs/2026-11-27-call-e2ee-design.md`, stage E-1): SFrame (RFC 9605) frames keyed
//! from an MLS (RFC 9420) group per call.
//!
//! No I/O, no clock and no threads: time is an argument, and the caller moves keys
//! between threads. Shared by the desktop client and the browser guest page; on
//! `wasm32-unknown-unknown` the browser supplies randomness (and the clock `openmls` reads
//! for key package lifetimes) with no feature to set.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod aad;
pub mod committer;
mod error;
pub mod identity;
pub mod keys;
pub mod kid;
mod mls;
pub mod replay;
pub mod safety;
pub mod sframe;
mod suite;

pub use aad::{ClearFields, HeartbeatFlags, MediaKind};
pub use error::{
    FrameError, IdentityError, KeyError, KidError, MetadataError, MlsError, OpenError,
    SafetyCodeError, SealError,
};
pub use identity::{Identity, RosterEntry, RosterLeaf};
pub use keys::{EpochKeys, HOLD_MAX_INDEX_BITS, KeyStore, MAX_COUNTER, PendingQueue, SenderKey};
pub use kid::Stream;
pub use mls::{
    CallContext, CallGroup, Commit, CommitOutcome, DeviceKey, PARLA_CALL_EXTENSION, PendingJoin,
    SFRAME_EXPORTER_LABEL, WelcomeRefused, random_group_id,
};
pub use replay::ReplayWindow;
pub use safety::{SafetyCode, SafetyEmoji, key_fingerprint, safety_code};
pub use suite::{MLS_CIPHERSUITE, SFRAME_SUITE, SUITE_NAME, SframeSuite};
