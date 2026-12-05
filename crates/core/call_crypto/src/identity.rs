//! Call identities (design doc sections 5.2 and 7.1): the MLS basic credential of a
//! member device is `<user_id>/<device_id>`, of a guest `guest:<guest_id>`.

use std::fmt;

use crate::error::IdentityError;

const GUEST_PREFIX: &str = "guest:";
/// Longest id part.
pub const MAX_ID_LEN: usize = 128;

/// Who a leaf of the call group is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Identity {
    /// A member's device.
    Member {
        /// The account.
        user_id: String,
        /// The device.
        device_id: String,
    },
    /// A guest from a link.
    Guest {
        /// The guest id of the call.
        guest_id: String,
    },
}

fn valid_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID_LEN && s.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
}

impl Identity {
    /// A member device's identity.
    pub fn member(user_id: &str, device_id: &str) -> Result<Self, IdentityError> {
        if !valid_part(user_id) || !valid_part(device_id) || user_id.starts_with(GUEST_PREFIX) {
            return Err(IdentityError::Invalid);
        }
        Ok(Identity::Member {
            user_id: user_id.to_owned(),
            device_id: device_id.to_owned(),
        })
    }

    /// A guest's identity.
    pub fn guest(guest_id: &str) -> Result<Self, IdentityError> {
        if !valid_part(guest_id) {
            return Err(IdentityError::Invalid);
        }
        Ok(Identity::Guest {
            guest_id: guest_id.to_owned(),
        })
    }

    /// Parses a credential identity.
    pub fn parse(bytes: &[u8]) -> Result<Self, IdentityError> {
        let s = std::str::from_utf8(bytes).map_err(|_| IdentityError::Invalid)?;
        if let Some(guest_id) = s.strip_prefix(GUEST_PREFIX) {
            return Identity::guest(guest_id);
        }
        let (user_id, device_id) = s.split_once('/').ok_or(IdentityError::Invalid)?;
        Identity::member(user_id, device_id)
    }

    /// The credential identity bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_string().into_bytes()
    }

    /// True for a guest.
    pub fn is_guest(&self) -> bool {
        matches!(self, Identity::Guest { .. })
    }

    /// The sender id the relay stamps on this leaf's media (`PacketWrapper.user_id`),
    /// checked against the KID's leaf (design doc section 4.3): the user id of a member,
    /// `guest:<guest_id>` of a guest.
    pub fn media_user_id(&self) -> Vec<u8> {
        match self {
            Identity::Member { user_id, .. } => user_id.as_bytes().to_vec(),
            Identity::Guest { .. } => self.to_bytes(),
        }
    }
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Identity::Member { user_id, device_id } => write!(f, "{user_id}/{device_id}"),
            Identity::Guest { guest_id } => write!(f, "{GUEST_PREFIX}{guest_id}"),
        }
    }
}

/// A leaf of the group: index, identity and signature key (the call identity key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RosterLeaf {
    /// MLS leaf index.
    pub leaf: u32,
    /// The credential's identity.
    pub identity: Identity,
    /// The leaf's Ed25519 public signature key.
    pub signature_key: Vec<u8>,
}

/// An entry of the server's call roster (design doc section 6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RosterEntry {
    /// The device or guest.
    pub identity: Identity,
    /// Its call identity key.
    pub identity_key: Vec<u8>,
}
