//! Wire types of the Parla protocol, version 1 (`docs/providers/native/protocol.md`).
//!
//! Types, constants and path builders only: no I/O. Shared by the client
//! provider and the server. Unknown JSON fields are ignored on input (R5);
//! unknown enum values, block and inline types and event types are kept, not
//! rejected.

#[macro_use]
mod macros;

mod account;
mod automation;
mod calls;
pub mod caps;
mod discovery;
mod documents;
mod error;
mod features;
mod files;
mod lists;
mod message;
mod parity;
pub mod paths;
mod people;
mod realtime;
mod richtext;
pub mod scopes;
mod search;
mod tracker;
mod wf_apps;
mod workspace;

pub use account::*;
pub use automation::*;
pub use calls::*;
pub use discovery::*;
pub use documents::*;
pub use error::*;
pub use features::*;
pub use files::*;
pub use lists::*;
pub use message::*;
pub use parity::*;
pub use people::*;
pub use realtime::*;
pub use richtext::*;
pub use search::*;
pub use tracker::*;
pub use wf_apps::*;
pub use workspace::*;

/// The protocol version this crate models.
pub const PROTOCOL_VERSION: u32 = 1;

/// Identifiers are opaque strings (§6.2).
pub type Id = String;
/// Microseconds since the Unix epoch (§6.3).
pub type Micros = u64;

/// List response of §6.6.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Page<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// `Option<Option<T>>` for `PATCH` bodies: absent leaves the field alone,
/// `null` clears it (§6.1). Use with `default`, `skip_serializing_if =
/// "Option::is_none"` and `with = "crate::nullable"`.
pub mod nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        v: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

pub(crate) fn is_zero(n: &u32) -> bool {
    *n == 0
}

pub(crate) fn default_true() -> bool {
    true
}

/// Percent-encode a query value or path segment.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests;
