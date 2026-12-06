//! The safety code of design doc section 7.4: the first 40 bits of the epoch's MLS
//! `epoch_authenticator` (RFC 9420 section 8.7), as 8 emoji of 5 bits each, or as 12
//! digits in four groups of three.

use crate::error::SafetyCodeError;

/// The 32 emoji, indexed by 5-bit value, with an English name for reading them aloud.
/// Single code points without variation selectors, so every platform shows one glyph;
/// taken from the start of the Matrix SAS list, with the cloud and heart (which need a
/// variation selector) replaced by its hat and glasses. The order is part of the format
/// (`tests/vectors.json`); never reorder it.
pub const EMOJI: [(&str, &str); 32] = [
    ("\u{1F436}", "dog"),
    ("\u{1F431}", "cat"),
    ("\u{1F981}", "lion"),
    ("\u{1F40E}", "horse"),
    ("\u{1F984}", "unicorn"),
    ("\u{1F437}", "pig"),
    ("\u{1F418}", "elephant"),
    ("\u{1F430}", "rabbit"),
    ("\u{1F43C}", "panda"),
    ("\u{1F413}", "rooster"),
    ("\u{1F427}", "penguin"),
    ("\u{1F422}", "turtle"),
    ("\u{1F41F}", "fish"),
    ("\u{1F419}", "octopus"),
    ("\u{1F98B}", "butterfly"),
    ("\u{1F337}", "flower"),
    ("\u{1F333}", "tree"),
    ("\u{1F335}", "cactus"),
    ("\u{1F344}", "mushroom"),
    ("\u{1F30F}", "globe"),
    ("\u{1F319}", "moon"),
    ("\u{1F3A9}", "hat"),
    ("\u{1F525}", "fire"),
    ("\u{1F34C}", "banana"),
    ("\u{1F34E}", "apple"),
    ("\u{1F353}", "strawberry"),
    ("\u{1F33D}", "corn"),
    ("\u{1F355}", "pizza"),
    ("\u{1F382}", "cake"),
    ("\u{1F453}", "glasses"),
    ("\u{1F600}", "smiley"),
    ("\u{1F916}", "robot"),
];

/// One emoji of a safety code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SafetyEmoji {
    /// Its 5-bit value, the index in [`EMOJI`]; UI text looks names up by it.
    pub index: u8,
    /// The emoji.
    pub symbol: &'static str,
    /// Its English name.
    pub name: &'static str,
}

/// A safety code in both forms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyCode {
    /// Bits 0 to 39, five at a time, most significant first.
    pub emoji: [SafetyEmoji; 8],
    /// The same 40 bits as a big-endian number modulo 10^12, as `"ddd ddd ddd ddd"`.
    /// The reduction keeps 39.86 of the 40 bits.
    pub digits: String,
}

/// The safety code of an epoch authenticator.
pub fn safety_code(epoch_authenticator: &[u8]) -> Result<SafetyCode, SafetyCodeError> {
    let first: [u8; 5] = epoch_authenticator
        .get(..5)
        .and_then(|b| b.try_into().ok())
        .ok_or(SafetyCodeError)?;
    let mut be = [0u8; 8];
    be[3..].copy_from_slice(&first);
    let bits = u64::from_be_bytes(be);
    let emoji = core::array::from_fn(|i| {
        let index = ((bits >> (35 - 5 * i)) & 0x1f) as u8;
        let (symbol, name) = EMOJI[usize::from(index)];
        SafetyEmoji {
            index,
            symbol,
            name,
        }
    });
    let n = bits % 1_000_000_000_000;
    let digits = format!(
        "{:03} {:03} {:03} {:03}",
        n / 1_000_000_000,
        (n / 1_000_000) % 1000,
        (n / 1000) % 1000,
        n % 1000
    );
    Ok(SafetyCode { emoji, digits })
}

/// A short fingerprint of a call identity key (design doc section 7.5), shown by a guest
/// page for its per-call key and by the admitting member's client beside the guest's
/// name, so the two can compare it: the first 80 bits of SHA-256 over the 32-byte Ed25519
/// public key, as five groups of four lowercase hex digits (`"6668 7aad f862 bd77 6c8f"`).
pub fn key_fingerprint(public_key: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(public_key);
    digest[..10]
        .chunks(2)
        .map(|c| format!("{:02x}{:02x}", c[0], c[1]))
        .collect::<Vec<_>>()
        .join(" ")
}
