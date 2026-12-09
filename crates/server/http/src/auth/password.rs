//! Argon2id password hashing and the password policy.

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};

use super::tokens::random_bytes;

/// Argon2id cost. The default follows current OWASP guidance (19 MiB, two
/// passes, one lane); tests configure something cheap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgonParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

impl Default for ArgonParams {
    fn default() -> Self {
        Self {
            memory_kib: 19 * 1024,
            iterations: 2,
            lanes: 1,
        }
    }
}

fn argon(p: &ArgonParams) -> Result<Argon2<'static>, String> {
    let params = Params::new(p.memory_kib, p.iterations, p.lanes, None)
        .map_err(|e| format!("argon2 parameters: {e}"))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// A PHC string for `password`.
pub fn hash(p: &ArgonParams, password: &str) -> Result<String, String> {
    argon(p)?
        .hash_password_with_salt(password.as_bytes(), &random_bytes(16))
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// Whether `password` matches the PHC string (the cost comes from the string).
pub fn verify(phc: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub const MIN_LENGTH: usize = 10;
pub const MAX_LENGTH: usize = 512;

/// Checks a new password: length, the common-password list and the user's
/// own identifiers. The error says what is wrong, never repeats the input.
pub fn check_policy(password: &str, identifiers: &[&str]) -> Result<(), &'static str> {
    let n = password.chars().count();
    if n < MIN_LENGTH {
        return Err("The password must be at least 10 characters long.");
    }
    if password.len() > MAX_LENGTH {
        return Err("The password must be at most 512 bytes long.");
    }
    let lower = password.to_lowercase();
    if COMMON.contains(&lower.as_str()) {
        return Err("That password is too common. Choose another.");
    }
    let first = lower.chars().next();
    if lower.chars().all(|c| Some(c) == first) {
        return Err("That password is too simple. Choose another.");
    }
    if identifiers
        .iter()
        .any(|i| !i.is_empty() && lower == i.to_lowercase())
    {
        return Err("The password must not be your handle or email address.");
    }
    Ok(())
}

/// A small embedded list of very common passwords of at least ten characters
/// (shorter ones fail the length rule anyway).
const COMMON: &[&str] = &[
    "1234567890",
    "12345678901",
    "123456789012",
    "0123456789",
    "0987654321",
    "1111111111",
    "0000000000",
    "1234512345",
    "qwertyuiop",
    "qwertyuiop1",
    "qwertyuiop123",
    "asdfghjkl1",
    "asdfghjklq",
    "zxcvbnm123",
    "1qaz2wsx3edc",
    "1q2w3e4r5t",
    "1q2w3e4r5t6y",
    "q1w2e3r4t5",
    "q1w2e3r4t5y6",
    "qwerty1234",
    "qwerty12345",
    "qwerty123456",
    "qwertyuiop12",
    "password12",
    "password123",
    "password1234",
    "password12345",
    "password123456",
    "password1!",
    "password!1",
    "passw0rd123",
    "p@ssw0rd123",
    "p@ssword123",
    "p@ssw0rd12",
    "mypassword",
    "mypassword1",
    "mypassword123",
    "letmein123",
    "letmein1234",
    "welcome123",
    "welcome1234",
    "welcome12345",
    "iloveyou12",
    "iloveyou123",
    "iloveyou1234",
    "adminadmin",
    "admin12345",
    "admin123456",
    "administrator",
    "administrator1",
    "changeme123",
    "changemenow",
    "trustno1234",
    "superman123",
    "football123",
    "baseball123",
    "monkey12345",
    "dragon12345",
    "sunshine123",
    "princess123",
    "abcdefghij",
    "abcdefghijk",
    "abcd123456",
    "abc1234567",
    "abcdef1234",
    "aaaaaaaaaa",
    "passwordpassword",
    "correcthorsebatterystaple",
    "starwars123",
    "internet123",
    "computer123",
    "whatever123",
    "freedom123",
    "shadow1234",
    "master1234",
    "michael123",
    "charlie123",
    "jennifer123",
    "samsung123",
    "default1234",
    "secret1234",
    "secret12345",
    "test123456",
    "testtest12",
    "parla123456",
];

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "a password to hash";

    #[test]
    fn new_hashes_verify() {
        let p = ArgonParams {
            memory_kib: 64,
            iterations: 1,
            lanes: 1,
        };
        let phc = hash(&p, PASSWORD).unwrap();
        assert!(phc.starts_with("$argon2id$v=19$m=64,t=1,p=1$"), "{phc}");
        assert!(verify(&phc, PASSWORD));
        assert!(!verify(&phc, "another password"));
    }
}
