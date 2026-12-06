//! The cipher suites, one constant each so the owner decisions of design doc section 12
//! (questions 1 and 2) are a one-line change: [`SFRAME_SUITE`], [`MLS_CIPHERSUITE`] and the
//! suite string [`SUITE_NAME`] the join answer carries (section 6.2).

use openmls::prelude::Ciphersuite;

/// SFrame cipher suites of RFC 9605 section 8.1 that this crate implements: the AES-GCM
/// ones with a full 16-byte tag. The AES-CTR suites with short tags are rejected in design
/// doc section 4.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SframeSuite {
    /// `AES_128_GCM_SHA256_128` (0x0004).
    AesGcm128Sha256,
    /// `AES_256_GCM_SHA512_128` (0x0005).
    AesGcm256Sha512,
}

impl SframeSuite {
    /// AEAD nonce length (`AEAD.Nn`), the same for both suites.
    pub const NONCE_LEN: usize = 12;
    /// AEAD tag length (`AEAD.Nt`), the same for both suites.
    pub const TAG_LEN: usize = 16;

    /// The IANA value of RFC 9605 section 8.1.
    pub const fn id(self) -> u16 {
        match self {
            SframeSuite::AesGcm128Sha256 => 0x0004,
            SframeSuite::AesGcm256Sha512 => 0x0005,
        }
    }

    /// The suite for an IANA value, if this crate implements it.
    pub const fn from_id(id: u16) -> Option<Self> {
        match id {
            0x0004 => Some(SframeSuite::AesGcm128Sha256),
            0x0005 => Some(SframeSuite::AesGcm256Sha512),
            _ => None,
        }
    }

    /// AEAD key length (`AEAD.Nk`), also the length of the MLS-exported base key
    /// (RFC 9605 section 5.2).
    pub const fn key_len(self) -> usize {
        match self {
            SframeSuite::AesGcm128Sha256 => 16,
            SframeSuite::AesGcm256Sha512 => 32,
        }
    }
}

/// The SFrame suite of every Parla call (design doc section 4.1).
pub const SFRAME_SUITE: SframeSuite = SframeSuite::AesGcm128Sha256;

/// The MLS cipher suite of every call group (design doc section 4.1): 0x0001,
/// `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`.
pub const MLS_CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

/// The suite string of the join answer's `e2ee.suite` (design doc section 6.2). An unknown
/// string is refused, never downgraded (section 11.4).
pub const SUITE_NAME: &str = "mls1-0x0001+sframe-0x0004";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suite_name_names_both_constants() {
        assert_eq!(
            SUITE_NAME,
            format!(
                "mls1-0x{:04x}+sframe-0x{:04x}",
                u16::from(MLS_CIPHERSUITE),
                SFRAME_SUITE.id()
            )
        );
    }

    #[test]
    fn ids_round_trip() {
        for s in [SframeSuite::AesGcm128Sha256, SframeSuite::AesGcm256Sha512] {
            assert_eq!(SframeSuite::from_id(s.id()), Some(s));
        }
        assert_eq!(SframeSuite::from_id(0x0001), None);
    }
}
