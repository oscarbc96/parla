//! The member side of an end-to-end encrypted relay call on Parla Server (design doc
//! `docs/specs/2026-11-27-call-e2ee-design.md`, sections 5.3 to 5.5, 6.2 and 7.2; protocol
//! P§9.5.3): a signed-in member device's MLS session, as a state machine with no IO.
//!
//! [`engine`] holds it. Events go in ([`Input`]: the join answer's group, the roster, key
//! packages, commits, Welcomes, the answers to what the engine asked for, a wake-up), effects
//! come out ([`Effect`]: a request to make, the epoch keys, a deadline). The engine opens no
//! socket, reads no clock (every call carries `now`, a monotonic [`std::time::Duration`] on
//! the driver's own clock), starts no thread and arms no timer: it names the one deadline it
//! needs and the driver wakes it. So the desktop app and the browser app (wasm32) drive the
//! same code. [`port`] is the seam to a host that does the IO (the browser app's page): its
//! answers in, the engine's effects out as ordered actions. [`wire`] maps the protocol's frames, bodies and the HTTP answers (status and body) to and
//! from it.
//!
//! What it covers: creating the group or joining it with a key package and a Welcome, applying
//! other devices' commits (catching up from the commits route after a gap, a reconnect or
//! `410`), and, when it is the committer (the lowest leaf on the roster, with failover to the
//! next every 3 seconds), batching joins, removing devices that left, replacing the leaf of a
//! device that joined again, and the hourly re-key. Every epoch's SFrame keys come out as an
//! [`Effect::Keys`]. The guest side is `native_call_guest`; both run on `call_crypto`.

pub mod driver;
pub mod engine;
pub mod port;
pub mod wire;

pub use engine::{
    AUDIENCE_GRACE, BATCH_WAIT, CommitAnswer, CommitsAfter, Config, ConfigError, Effect, Failure,
    GroupClaim, Input, JOIN_RESEND, JOIN_TIMEOUT, MAX_ADDS_PER_COMMIT, MAX_BAD_WELCOMES,
    MAX_BUFFERED, MAX_JOINS, MAX_PENDING, MemberState, OutgoingCommit, Phase, REKEY_INTERVAL,
    RESET_AFTER, RequestFailure, RosterDevice, Seat, UnknownLeaf, step,
};
