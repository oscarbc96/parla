//! SFrame (RFC 9605): the header of section 4.3, the key and salt derivation of 4.4.2 and
//! the AEAD operation of 4.4.3, on RustCrypto `aes-gcm` and `hkdf`.
//!
//! [`SealKey`] is encrypt-only and [`OpenKey`] decrypt-only (section 4.4.1). Neither keeps
//! a counter: [`crate::SenderKey`] owns the counter of a sender's stream and
//! [`crate::KeyStore`] the replay window of each receiver key.

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes128Gcm, Aes256Gcm, Nonce, Tag};
use hkdf::Hkdf;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

use crate::error::FrameError;
use crate::suite::SframeSuite;

/// The longest header: a config byte, an 8-byte KID and an 8-byte CTR.
pub const MAX_HEADER_LEN: usize = 17;

/// An SFrame header: key id and counter (RFC 9605 section 4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Key id.
    pub kid: u64,
    /// Counter.
    pub ctr: u64,
}

fn byte_len(v: u64) -> usize {
    // Minimum number of big-endian bytes for v >= 8.
    8 - (v.leading_zeros() as usize / 8)
}

impl Header {
    /// Encodes the header in its minimal form into `out`, returning the length used.
    pub fn encode_into(&self, out: &mut [u8; MAX_HEADER_LEN]) -> usize {
        let mut config = 0u8;
        let mut len = 1;
        if self.kid < 8 {
            config |= (self.kid as u8) << 4;
        } else {
            let n = byte_len(self.kid);
            config |= 0x80 | (((n - 1) as u8) << 4);
            out[len..len + n].copy_from_slice(&self.kid.to_be_bytes()[8 - n..]);
            len += n;
        }
        if self.ctr < 8 {
            config |= self.ctr as u8;
        } else {
            let n = byte_len(self.ctr);
            config |= 0x08 | ((n - 1) as u8);
            out[len..len + n].copy_from_slice(&self.ctr.to_be_bytes()[8 - n..]);
            len += n;
        }
        out[0] = config;
        len
    }

    /// The encoded header.
    pub fn to_vec(&self) -> Vec<u8> {
        let mut buf = [0u8; MAX_HEADER_LEN];
        let len = self.encode_into(&mut buf);
        buf[..len].to_vec()
    }

    /// Parses a header at the start of `bytes`, returning it and its length. Encodings
    /// that are not minimal, which RFC 9605 section 4.3 forbids, are refused.
    pub fn parse(bytes: &[u8]) -> Result<(Header, usize), FrameError> {
        let config = *bytes.first().ok_or(FrameError::Malformed)?;
        let mut pos = 1;
        let mut field = |extended: bool, bits: u8| -> Result<u64, FrameError> {
            if !extended {
                return Ok(u64::from(bits));
            }
            let n = usize::from(bits) + 1;
            let raw = bytes.get(pos..pos + n).ok_or(FrameError::Malformed)?;
            pos += n;
            let mut be = [0u8; 8];
            be[8 - n..].copy_from_slice(raw);
            let v = u64::from_be_bytes(be);
            if v < 8 || byte_len(v) != n {
                return Err(FrameError::Malformed);
            }
            Ok(v)
        };
        let kid = field(config & 0x80 != 0, (config >> 4) & 0x07)?;
        let ctr = field(config & 0x08 != 0, config & 0x07)?;
        Ok((Header { kid, ctr }, pos))
    }
}

/// The `sframe_key` and `sframe_salt` of one KID (RFC 9605 section 4.4.2). Zeroised on
/// drop.
pub struct KeySalt {
    key: Zeroizing<Vec<u8>>,
    salt: Zeroizing<[u8; SframeSuite::NONCE_LEN]>,
}

impl KeySalt {
    /// `sframe_key`.
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// `sframe_salt`.
    pub fn salt(&self) -> &[u8] {
        &self.salt[..]
    }
}

impl std::fmt::Debug for KeySalt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeySalt(..)")
    }
}

fn label(prefix: &[u8], kid: u64, suite: SframeSuite) -> Vec<u8> {
    let mut l = Vec::with_capacity(prefix.len() + 10);
    l.extend_from_slice(prefix);
    l.extend_from_slice(&kid.to_be_bytes());
    l.extend_from_slice(&suite.id().to_be_bytes());
    l
}

/// Derives the key and salt of `kid` from `base_key` (RFC 9605 section 4.4.2). The RFC
/// takes a base key of any length (its 0x0005 vector uses 16 bytes); keys exported from
/// MLS are `AEAD.Nk` bytes, which [`crate::EpochKeys::new`] enforces.
pub fn derive_key_salt(
    suite: SframeSuite,
    kid: u64,
    base_key: &[u8],
) -> Result<KeySalt, FrameError> {
    if base_key.is_empty() {
        return Err(FrameError::KeyLength);
    }
    let key_label = label(b"SFrame 1.0 Secret key ", kid, suite);
    let salt_label = label(b"SFrame 1.0 Secret salt ", kid, suite);
    let mut key = Zeroizing::new(vec![0u8; suite.key_len()]);
    let mut salt = Zeroizing::new([0u8; SframeSuite::NONCE_LEN]);
    // HKDF-Extract("", base_key): an empty salt is the hash length of zeros (RFC 5869).
    match suite {
        SframeSuite::AesGcm128Sha256 => {
            let hk = Hkdf::<Sha256>::new(Some(&[]), base_key);
            hk.expand(&key_label, &mut key)
                .map_err(|_| FrameError::KeyLength)?;
            hk.expand(&salt_label, &mut salt[..])
                .map_err(|_| FrameError::KeyLength)?;
        }
        SframeSuite::AesGcm256Sha512 => {
            let hk = Hkdf::<Sha512>::new(Some(&[]), base_key);
            hk.expand(&key_label, &mut key)
                .map_err(|_| FrameError::KeyLength)?;
            hk.expand(&salt_label, &mut salt[..])
                .map_err(|_| FrameError::KeyLength)?;
        }
    }
    Ok(KeySalt { key, salt })
}

/// AES-GCM with its key schedule; `aes-gcm` and `aes` zeroise it on drop (feature
/// `zeroize`).
enum Aead {
    A128(Box<Aes128Gcm>),
    A256(Box<Aes256Gcm>),
}

/// Key material of one KID: the cipher and the salt.
struct Keyed {
    kid: u64,
    aead: Aead,
    salt: Zeroizing<[u8; SframeSuite::NONCE_LEN]>,
}

impl Keyed {
    fn new(suite: SframeSuite, kid: u64, base_key: &[u8]) -> Result<Self, FrameError> {
        let ks = derive_key_salt(suite, kid, base_key)?;
        let aead = match suite {
            SframeSuite::AesGcm128Sha256 => Aead::A128(Box::new(
                Aes128Gcm::new_from_slice(&ks.key).map_err(|_| FrameError::KeyLength)?,
            )),
            SframeSuite::AesGcm256Sha512 => Aead::A256(Box::new(
                Aes256Gcm::new_from_slice(&ks.key).map_err(|_| FrameError::KeyLength)?,
            )),
        };
        Ok(Keyed {
            kid,
            aead,
            salt: ks.salt.clone(),
        })
    }

    fn nonce(&self, ctr: u64) -> [u8; SframeSuite::NONCE_LEN] {
        // nonce = salt XOR encode_big_endian(CTR, Nn) (RFC 9605 section 4.4.3).
        let mut nonce = *self.salt;
        for (n, c) in nonce[4..].iter_mut().zip(ctr.to_be_bytes()) {
            *n ^= c;
        }
        nonce
    }
}

/// Builds `header || metadata` on the stack; both are bounded.
pub(crate) struct AadBuf {
    buf: [u8; MAX_HEADER_LEN + crate::aad::MAX_METADATA_LEN],
    len: usize,
}

impl AadBuf {
    pub(crate) fn new(header: &[u8], metadata: &[u8]) -> Result<Self, FrameError> {
        let mut buf = [0u8; MAX_HEADER_LEN + crate::aad::MAX_METADATA_LEN];
        let len = header.len() + metadata.len();
        if header.len() > MAX_HEADER_LEN || len > buf.len() {
            return Err(FrameError::Malformed);
        }
        buf[..header.len()].copy_from_slice(header);
        buf[header.len()..len].copy_from_slice(metadata);
        Ok(AadBuf { buf, len })
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// An encrypt-only key of one KID.
pub struct SealKey(Keyed);

impl SealKey {
    /// Derives the key of `kid` from `base_key`.
    pub fn new(suite: SframeSuite, kid: u64, base_key: &[u8]) -> Result<Self, FrameError> {
        Keyed::new(suite, kid, base_key).map(SealKey)
    }

    /// The key id.
    pub fn kid(&self) -> u64 {
        self.0.kid
    }

    /// `header || ciphertext || tag` of `plaintext` at counter `ctr`, with `metadata`
    /// authenticated (RFC 9605 section 4.4.3). The caller guarantees `ctr` is never
    /// reused for this KID.
    pub(crate) fn seal(
        &self,
        ctr: u64,
        metadata: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, FrameError> {
        let mut header = [0u8; MAX_HEADER_LEN];
        let hlen = Header {
            kid: self.0.kid,
            ctr,
        }
        .encode_into(&mut header);
        let aad = AadBuf::new(&header[..hlen], metadata)?;
        let nonce = self.0.nonce(ctr);
        let mut out = Vec::with_capacity(hlen + plaintext.len() + SframeSuite::TAG_LEN);
        out.extend_from_slice(&header[..hlen]);
        out.extend_from_slice(plaintext);
        let body = &mut out[hlen..];
        let nonce = Nonce::try_from(&nonce[..]).map_err(|_| FrameError::Malformed)?;
        let tag = match &self.0.aead {
            Aead::A128(c) => c.encrypt_inout_detached(&nonce, aad.as_slice(), body.into()),
            Aead::A256(c) => c.encrypt_inout_detached(&nonce, aad.as_slice(), body.into()),
        }
        .map_err(|_| FrameError::Auth)?;
        out.extend_from_slice(&tag);
        Ok(out)
    }
}

/// A decrypt-only key of one KID.
pub struct OpenKey(Keyed);

impl OpenKey {
    /// Derives the key of `kid` from `base_key`.
    pub fn new(suite: SframeSuite, kid: u64, base_key: &[u8]) -> Result<Self, FrameError> {
        Keyed::new(suite, kid, base_key).map(OpenKey)
    }

    /// The key id.
    pub fn kid(&self) -> u64 {
        self.0.kid
    }

    /// Decrypts a whole SFrame ciphertext whose header was parsed as `header` (`hlen`
    /// bytes). The tag is checked in constant time by `aes-gcm`; nothing is returned
    /// unless it verifies.
    pub(crate) fn open(
        &self,
        header: Header,
        hlen: usize,
        metadata: &[u8],
        frame: &[u8],
    ) -> Result<Vec<u8>, FrameError> {
        if header.kid != self.0.kid {
            return Err(FrameError::Malformed);
        }
        if frame.len() < hlen + SframeSuite::TAG_LEN {
            return Err(FrameError::Malformed);
        }
        let aad = AadBuf::new(&frame[..hlen], metadata)?;
        let (body, tag) = frame[hlen..].split_at(frame.len() - hlen - SframeSuite::TAG_LEN);
        let nonce = self.0.nonce(header.ctr);
        let nonce = Nonce::try_from(&nonce[..]).map_err(|_| FrameError::Malformed)?;
        let tag = Tag::try_from(tag).map_err(|_| FrameError::Malformed)?;
        let mut out = body.to_vec();
        let ok = match &self.0.aead {
            Aead::A128(c) => {
                c.decrypt_inout_detached(&nonce, aad.as_slice(), out.as_mut_slice().into(), &tag)
            }
            Aead::A256(c) => {
                c.decrypt_inout_detached(&nonce, aad.as_slice(), out.as_mut_slice().into(), &tag)
            }
        };
        match ok {
            Ok(()) => Ok(out),
            Err(_) => Err(FrameError::Auth),
        }
    }
}

/// The raw RFC 9605 operations, with the counter chosen by the caller. They exist for
/// test vectors and interoperability tests: reusing a counter with one key breaks
/// AES-GCM, so media code uses [`crate::SenderKey`], which owns its counter.
pub mod hazmat {
    use super::*;

    /// `encrypt(CTR, KID, metadata, plaintext)` of RFC 9605 section 4.4.3, the key
    /// derived from `base_key`.
    pub fn encrypt(
        suite: SframeSuite,
        base_key: &[u8],
        kid: u64,
        ctr: u64,
        metadata: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, FrameError> {
        SealKey::new(suite, kid, base_key)?.seal(ctr, metadata, plaintext)
    }

    /// `decrypt(metadata, sframe_ciphertext)` of RFC 9605 section 4.4.4, the key of
    /// the header's KID derived from `base_key`.
    pub fn decrypt(
        suite: SframeSuite,
        base_key: &[u8],
        metadata: &[u8],
        frame: &[u8],
    ) -> Result<Vec<u8>, FrameError> {
        let (header, hlen) = Header::parse(frame)?;
        OpenKey::new(suite, header.kid, base_key)?.open(header, hlen, metadata, frame)
    }
}
