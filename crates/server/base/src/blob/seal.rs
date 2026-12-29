//! Streaming authenticated encryption of blob files.
//!
//! File layout: a 36 byte header, then chunks. The header is
//! `"PARLABLB1" | version u8 | algorithm u8 | 0u16 | key id u32 | chunk size u32
//! | salt [16]`, all big-endian. Each chunk is `chunk size` bytes of plaintext
//! (the last one 1 to `chunk size`, or 0 for an empty file) followed by a 16
//! byte Poly1305 tag. The cipher is XChaCha20-Poly1305 under a per-file key
//! (HKDF-SHA256 of the organisation's `blob` key and the salt). The nonce is
//! the chunk index; the associated data is the header and a flag that is 1
//! for the final chunk, so reordering, dropping or appending chunks fails.
//!
//! Plaintext size and chunk positions follow from the file length, so range
//! reads decrypt only the chunks they touch.

use std::io;
use std::sync::Arc;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use parla_server_ext::{BlobError, KeyError, KeyProvider};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::auth::tokens::random_bytes;

pub const MAGIC: &[u8; 8] = b"PARLABLB";
pub const HEADER_LEN: usize = 36;
pub const TAG: usize = 16;
pub const DEFAULT_CHUNK: u32 = 64 * 1024;
/// Largest chunk a header may declare (bounds memory on a hostile file).
const MAX_CHUNK: u32 = 4 * 1024 * 1024;

fn bad(msg: &'static str) -> BlobError {
    BlobError::Io(io::Error::new(io::ErrorKind::InvalidData, msg))
}

/// A key the provider cannot give now (`Failed`) is not a damaged file, so a
/// caller that fails the export on a refused store fails on it; a retired or
/// foreign key stays an unreadable file.
fn key_error(e: KeyError, msg: &'static str) -> BlobError {
    match e {
        KeyError::Failed(_) => BlobError::Io(io::Error::other(e.to_string())),
        KeyError::Off | KeyError::UnknownKey(_) => bad(msg),
    }
}

/// Keys and naming for the encrypted disk store of one organisation.
#[derive(Clone)]
pub struct BlobCrypto {
    keys: Arc<dyn KeyProvider>,
    org: String,
}

impl BlobCrypto {
    /// `None` when the provider has encryption off.
    pub fn new(keys: Arc<dyn KeyProvider>, org: impl Into<String>) -> Option<Self> {
        keys.enabled().then(|| Self {
            keys,
            org: org.into(),
        })
    }

    /// The on-disk name of the blob with plaintext key `key`: a keyed hash,
    /// so a file name reveals neither the content hash nor that two
    /// organisations hold the same file.
    pub fn name_of(&self, key: &str) -> Result<String, BlobError> {
        let k = self
            .keys
            .stable_key(&self.org, "blob-path")
            .map_err(|e| key_error(e, "the blob naming key is unavailable"))?;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(k.as_bytes())
            .map_err(|_| bad("the blob naming key is unusable"))?;
        mac.update(key.as_bytes());
        Ok(mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    fn file_cipher(&self, key_id: u32, salt: &[u8]) -> Result<XChaCha20Poly1305, BlobError> {
        let k = self
            .keys
            .data_key(&self.org, key_id, "blob")
            .map_err(|e| key_error(e, "the blob key is unavailable"))?;
        let hk = Hkdf::<Sha256>::new(Some(salt), k.as_bytes());
        let mut fk = Zeroizing::new([0u8; 32]);
        hk.expand(b"parla blob file v1", fk.as_mut_slice())
            .map_err(|_| bad("key derivation failed"))?;
        Ok(XChaCha20Poly1305::new(<&Key>::from(&*fk)))
    }

    /// Starts encrypting a new file under the current key.
    pub fn encryptor(&self) -> Result<Encryptor, BlobError> {
        let id = self
            .keys
            .current(&self.org)
            .ok_or_else(|| bad("encryption is off"))?;
        let salt = random_bytes(16);
        let mut header = [0u8; HEADER_LEN];
        header[..8].copy_from_slice(MAGIC);
        header[8] = 1;
        header[9] = 1;
        header[12..16].copy_from_slice(&id.to_be_bytes());
        header[16..20].copy_from_slice(&DEFAULT_CHUNK.to_be_bytes());
        header[20..].copy_from_slice(&salt);
        Ok(Encryptor {
            cipher: self.file_cipher(id, &salt)?,
            header,
            chunk: DEFAULT_CHUNK as usize,
            buf: Vec::new(),
            index: 0,
        })
    }

    /// Reads a file's header and prepares to decrypt it. Fails for a file
    /// that is not ours, and for a key that is not available.
    pub fn decryptor(&self, header: &[u8]) -> Result<Decryptor, BlobError> {
        if header.len() < HEADER_LEN || &header[..8] != MAGIC || header[8] != 1 || header[9] != 1 {
            return Err(bad("not an encrypted blob"));
        }
        let id = u32::from_be_bytes(header[12..16].try_into().expect("4 bytes"));
        let chunk = u32::from_be_bytes(header[16..20].try_into().expect("4 bytes"));
        if chunk == 0 || chunk > MAX_CHUNK {
            return Err(bad("invalid chunk size"));
        }
        let mut h = [0u8; HEADER_LEN];
        h.copy_from_slice(&header[..HEADER_LEN]);
        Ok(Decryptor {
            cipher: self.file_cipher(id, &header[20..HEADER_LEN])?,
            header: h,
            chunk: chunk as usize,
        })
    }
}

/// True when `head` starts an encrypted blob.
pub fn is_encrypted(head: &[u8]) -> bool {
    head.len() >= MAGIC.len() && &head[..MAGIC.len()] == MAGIC
}

fn nonce(index: u64) -> [u8; 24] {
    let mut n = [0u8; 24];
    n[16..].copy_from_slice(&index.to_be_bytes());
    n
}

fn aad(header: &[u8; HEADER_LEN], last: bool) -> [u8; HEADER_LEN + 1] {
    let mut a = [0u8; HEADER_LEN + 1];
    a[..HEADER_LEN].copy_from_slice(header);
    a[HEADER_LEN] = u8::from(last);
    a
}

pub struct Encryptor {
    cipher: XChaCha20Poly1305,
    header: [u8; HEADER_LEN],
    chunk: usize,
    buf: Vec<u8>,
    index: u64,
}

impl Encryptor {
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    fn seal(&mut self, plain: &[u8], last: bool) -> Vec<u8> {
        let ct = self
            .cipher
            .encrypt(
                &XNonce::from(nonce(self.index)),
                Payload {
                    msg: plain,
                    aad: &aad(&self.header, last),
                },
            )
            .expect("encryption of an in-memory chunk cannot fail");
        self.index += 1;
        ct
    }

    /// Adds plaintext; returns the ciphertext of every chunk that is now
    /// known not to be the last. The final chunk is held back.
    pub fn push(&mut self, data: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        while self.buf.len() > self.chunk {
            let rest = self.buf.split_off(self.chunk);
            let chunk = std::mem::replace(&mut self.buf, rest);
            out.extend_from_slice(&self.seal(&chunk, false));
        }
        out
    }

    /// The final chunk.
    pub fn finish(mut self) -> Vec<u8> {
        let last = std::mem::take(&mut self.buf);
        self.seal(&last, true)
    }
}

#[derive(Clone)]
pub struct Decryptor {
    cipher: XChaCha20Poly1305,
    header: [u8; HEADER_LEN],
    chunk: usize,
}

impl Decryptor {
    pub fn chunk(&self) -> u64 {
        self.chunk as u64
    }

    fn stride(&self) -> u64 {
        (self.chunk + TAG) as u64
    }

    /// Number of chunks of a file of `file_len` bytes.
    pub fn chunks(&self, file_len: u64) -> Result<u64, BlobError> {
        let body = file_len
            .checked_sub(HEADER_LEN as u64)
            .filter(|b| *b >= TAG as u64)
            .ok_or_else(|| bad("truncated encrypted blob"))?;
        let n = body.div_ceil(self.stride());
        let last = body - (n - 1) * self.stride();
        if last < TAG as u64 {
            return Err(bad("truncated encrypted blob"));
        }
        Ok(n)
    }

    /// The plaintext size of a file of `file_len` bytes.
    pub fn plain_len(&self, file_len: u64) -> Result<u64, BlobError> {
        let n = self.chunks(file_len)?;
        Ok(file_len - HEADER_LEN as u64 - n * TAG as u64)
    }

    /// File offset and length of chunk `index` of a file of `file_len` bytes.
    pub fn locate(&self, index: u64, file_len: u64) -> Result<(u64, usize, bool), BlobError> {
        let n = self.chunks(file_len)?;
        let off = HEADER_LEN as u64 + index * self.stride();
        let last = index + 1 == n;
        let len = if last { file_len - off } else { self.stride() };
        Ok((off, len as usize, last))
    }

    pub fn open(&self, index: u64, last: bool, ct: &[u8]) -> Result<Vec<u8>, BlobError> {
        self.cipher
            .decrypt(
                &XNonce::from(nonce(index)),
                Payload {
                    msg: ct,
                    aad: &aad(&self.header, last),
                },
            )
            .map_err(|_| bad("an encrypted blob failed authentication"))
    }
}
