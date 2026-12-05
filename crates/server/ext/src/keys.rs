//! The `KeyProvider` seam: where encryption keys come from (spec 9.3, 11).

use zeroize::Zeroizing;

/// A 32 byte key for one organisation and purpose. The bytes are wiped when
/// the value is dropped and never printed.
#[derive(Clone)]
pub struct DataKey(Zeroizing<[u8; 32]>);

impl DataKey {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for DataKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataKey(..)")
    }
}

/// Why a key could not be produced. Messages never carry key material.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// Encryption at rest is not configured.
    #[error("encryption at rest is off")]
    Off,
    /// The provider has no key with that id (a retired or foreign key).
    #[error("unknown key id {0}")]
    UnknownKey(u32),
    /// The provider failed (store unreachable, wrong master key, ...).
    #[error("key provider failed: {0}")]
    Failed(String),
}

/// Supplies encryption keys. Keys are identified by a number so that data
/// written under an old key stays readable after a rotation: new data is
/// sealed with [`current`](Self::current), old data names its key id.
///
/// Implementations are synchronous and cache; the server calls them from
/// blocking contexts and from the blob stream.
pub trait KeyProvider: Send + Sync + 'static {
    /// True when data at rest is encrypted.
    fn enabled(&self) -> bool;

    /// The id new data is sealed with, or `None` when encryption is off.
    fn current(&self, org: &str) -> Option<u32>;

    /// The key of `org` for `purpose` (`blob`, `blob-path`, `field:totp`,
    /// `password-pepper`, ...) under key id `key_id`. The same inputs always
    /// give the same key; different purposes give unrelated keys.
    fn data_key(&self, org: &str, key_id: u32, purpose: &str) -> Result<DataKey, KeyError>;

    /// A key for `purpose` that does not change when data keys rotate. The
    /// server names blob files with it, so a rotation never orphans a file.
    /// The default asks for key id 1.
    fn stable_key(&self, org: &str, purpose: &str) -> Result<DataKey, KeyError> {
        self.data_key(org, 1, purpose)
    }

    /// A short human description for `doctor` and discovery of the posture
    /// (never a secret): for example `master key, generation 2`.
    fn describe(&self) -> String {
        if self.enabled() {
            "enabled".to_owned()
        } else {
            "off".to_owned()
        }
    }
}

/// The provider when nothing is configured: encryption is off.
pub struct NoKeys;

impl KeyProvider for NoKeys {
    fn enabled(&self) -> bool {
        false
    }
    fn current(&self, _org: &str) -> Option<u32> {
        None
    }
    fn data_key(&self, _org: &str, _key_id: u32, _purpose: &str) -> Result<DataKey, KeyError> {
        Err(KeyError::Off)
    }
}
