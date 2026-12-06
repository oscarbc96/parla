//! Time-based one-time passwords (RFC 6238, HMAC-SHA1, six digits, 30 s) and
//! recovery codes.

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

use super::tokens::{random_bytes, sha256_hex};

pub const STEP_SECONDS: u64 = 30;
pub const DIGITS: usize = 6;
/// Steps either side of the current one that still count (clock drift).
pub const WINDOW: u64 = 1;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = buf << 8 | u32::from(b);
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let (mut buf, mut bits) = (0u32, 0u32);
    let mut out = vec![];
    for c in s.chars().filter(|c| *c != '=' && !c.is_whitespace()) {
        let v = B32
            .iter()
            .position(|&x| x as char == c.to_ascii_uppercase())? as u32;
        buf = buf << 5 | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

/// A new 160-bit secret.
pub fn new_secret() -> Vec<u8> {
    random_bytes(20)
}

/// The code of one 30 second step (RFC 4226 truncation).
pub fn code_at(secret: &[u8], step: u64) -> String {
    let mut mac =
        <Hmac<Sha1> as KeyInit>::new_from_slice(secret).expect("hmac takes any key length");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 15) as usize;
    let n = u32::from_be_bytes([h[off] & 0x7f, h[off + 1], h[off + 2], h[off + 3]]);
    format!("{:0width$}", n % 10u32.pow(DIGITS as u32), width = DIGITS)
}

pub fn step_of(now_s: u64) -> u64 {
    now_s / STEP_SECONDS
}

/// The step `code` matches within the drift window, if any. Checks every
/// candidate (no early exit on the first mismatch of a digit).
pub fn matching_step(secret: &[u8], code: &str, now_s: u64) -> Option<u64> {
    let code = code.trim();
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = step_of(now_s);
    let mut found = None;
    for step in now.saturating_sub(WINDOW)..=now + WINDOW {
        if super::tokens::ct_eq_str(&code_at(secret, step), code) {
            found = Some(step);
        }
    }
    found
}

/// The `otpauth://` URI authenticator apps import.
pub fn otpauth_uri(issuer: &str, account: &str, secret: &[u8]) -> String {
    let enc = |s: &str| {
        let mut o = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                o.push(b as char);
            } else {
                o.push_str(&format!("%{b:02X}"));
            }
        }
        o
    };
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP_SECONDS}",
        enc(issuer),
        enc(account),
        base32_encode(secret),
        enc(issuer)
    )
}

pub const RECOVERY_CODES: usize = 10;

/// Ten recovery codes like `k3j9d-x2m7q`.
pub fn new_recovery_codes() -> Vec<String> {
    (0..RECOVERY_CODES)
        .map(|_| {
            let s = base32_encode(&random_bytes(7)).to_lowercase();
            format!("{}-{}", &s[..5], &s[5..10])
        })
        .collect()
}

/// The stored form of a recovery code (case and dashes do not matter).
pub fn recovery_hash(code: &str) -> String {
    let norm: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    sha256_hex(&format!("recovery:{norm}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 appendix B (HMAC-SHA1, T = 59 s, step 1), the last six digits of 94287082.
    #[test]
    fn rfc_6238_vector() {
        assert_eq!(code_at(b"12345678901234567890", step_of(59)), "287082");
    }
}
