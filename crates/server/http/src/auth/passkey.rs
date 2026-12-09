//! The narrow WebAuthn subset behind passkeys: registration with `none`
//! attestation (no attestation chain is checked) and assertion, both for
//! ES256 (ECDSA over P-256 with SHA-256, COSE algorithm -7).
//!
//! Ed25519 (COSE -8) is not offered: it would need another signature crate
//! and every mainstream authenticator supports ES256.
//!
//! The verifier is pure: it takes the relying party (derived from the public
//! URL), the challenge the server issued and what the browser returned, and
//! answers with the data to store or an error. Challenges live in
//! [`Challenges`]: single use, short life, bound to a browser session (or,
//! for the API, to a user and device), at most [`CHALLENGE_CAP`] at a time.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use super::cbor::{self, Value};

/// COSE algorithm number of ES256.
pub const ALG_ES256: i64 = -7;
/// How long a challenge may be answered.
pub const CHALLENGE_TTL_US: u64 = 120 * 1_000_000;
/// Challenges held at once; the oldest go first.
pub const CHALLENGE_CAP: usize = 4096;
const MAX_CLIENT_DATA: usize = 4096;
const MAX_ATTESTATION: usize = 16 * 1024;
const MAX_ASSERTION_DATA: usize = 1024;

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_AT: u8 = 0x40;
const FLAG_ED: u8 = 0x80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rp {
    /// The registrable domain or host the credential is scoped to.
    pub id: String,
    /// The exact origin the browser reports (`https://host[:port]`).
    pub origin: String,
}

/// The relying party of a public URL.
pub fn rp_from_url(public_url: &str) -> Option<Rp> {
    let u = url::Url::parse(public_url).ok()?;
    let host = u.host_str()?.trim_matches(['[', ']']).to_owned();
    Some(Rp {
        id: host,
        origin: u.origin().ascii_serialization(),
    })
}

/// Passkeys need a secure context: https, or http on a loopback host.
pub fn allowed_for_url(public_url: &str) -> bool {
    let Ok(u) = url::Url::parse(public_url) else {
        return false;
    };
    match u.scheme() {
        "https" => true,
        "http" => {
            matches!(
                u.host(),
                Some(url::Host::Ipv4(a)) if a.is_loopback()
            ) || matches!(u.host(), Some(url::Host::Ipv6(a)) if a.is_loopback())
                || matches!(u.host(), Some(url::Host::Domain("localhost")))
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Register,
    Assert,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PasskeyError {
    /// The request is malformed.
    Malformed(&'static str),
    /// The ceremony does not match what the server issued or the policy.
    Rejected(&'static str),
}

impl std::fmt::Display for PasskeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PasskeyError::Malformed(m) | PasskeyError::Rejected(m) => f.write_str(m),
        }
    }
}

type R<T> = Result<T, PasskeyError>;

/// What registration yields, to be stored.
#[derive(Clone, Debug)]
pub struct Registered {
    pub credential_id: Vec<u8>,
    pub alg: i64,
    /// SEC1 uncompressed point (65 bytes).
    pub public_key: Vec<u8>,
    pub sign_count: u32,
    pub user_verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub sign_count: u32,
    pub user_verified: bool,
}

pub struct Assertion<'a> {
    pub client_data_json: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub signature: &'a [u8],
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() > 64 * 1024 {
        return None;
    }
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

fn check_client_data(rp: &Rp, kind: Kind, challenge: &[u8], raw: &[u8]) -> R<()> {
    if raw.len() > MAX_CLIENT_DATA {
        return Err(PasskeyError::Malformed("client data is too large"));
    }
    let v: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|_| PasskeyError::Malformed("client data is not JSON"))?;
    let want = match kind {
        Kind::Register => "webauthn.create",
        Kind::Assert => "webauthn.get",
    };
    if v["type"].as_str() != Some(want) {
        return Err(PasskeyError::Rejected("wrong ceremony type"));
    }
    let got = v["challenge"]
        .as_str()
        .and_then(b64_decode)
        .ok_or(PasskeyError::Malformed("no challenge in client data"))?;
    if !super::tokens::ct_eq(&got, challenge) {
        return Err(PasskeyError::Rejected("the challenge does not match"));
    }
    if v["origin"].as_str() != Some(rp.origin.as_str()) {
        return Err(PasskeyError::Rejected("the origin is not this server"));
    }
    if v["crossOrigin"].as_bool() == Some(true) {
        return Err(PasskeyError::Rejected(
            "cross-origin ceremonies are refused",
        ));
    }
    Ok(())
}

struct AuthData<'a> {
    rp_hash: &'a [u8],
    flags: u8,
    count: u32,
    rest: &'a [u8],
}

fn split_auth_data(d: &[u8]) -> R<AuthData<'_>> {
    if d.len() < 37 {
        return Err(PasskeyError::Malformed("authenticator data is too short"));
    }
    Ok(AuthData {
        rp_hash: &d[..32],
        flags: d[32],
        count: u32::from_be_bytes(d[33..37].try_into().unwrap()),
        rest: &d[37..],
    })
}

fn check_flags(rp: &Rp, ad: &AuthData<'_>, require_uv: bool) -> R<()> {
    if ad.rp_hash != Sha256::digest(rp.id.as_bytes()).as_slice() {
        return Err(PasskeyError::Rejected(
            "the relying party id does not match",
        ));
    }
    if ad.flags & FLAG_UP == 0 {
        return Err(PasskeyError::Rejected("user presence was not shown"));
    }
    if require_uv && ad.flags & FLAG_UV == 0 {
        return Err(PasskeyError::Rejected("user verification is required"));
    }
    Ok(())
}

/// Verifies a registration (`navigator.credentials.create`) answer.
pub fn verify_registration(
    rp: &Rp,
    challenge: &[u8],
    client_data_json: &[u8],
    attestation_object: &[u8],
    require_uv: bool,
) -> R<Registered> {
    check_client_data(rp, Kind::Register, challenge, client_data_json)?;
    if attestation_object.len() > MAX_ATTESTATION {
        return Err(PasskeyError::Malformed("attestation is too large"));
    }
    let obj = cbor::parse(attestation_object).map_err(PasskeyError::Malformed)?;
    let key = |k: &str| obj.get(&Value::Text(k.into()));
    if key("fmt").and_then(Value::as_text) != Some("none") {
        return Err(PasskeyError::Rejected(
            "only attestation format `none` is accepted",
        ));
    }
    match key("attStmt") {
        Some(Value::Map(m)) if m.is_empty() => {}
        _ => {
            return Err(PasskeyError::Rejected(
                "the attestation statement must be empty",
            ));
        }
    }
    let auth = key("authData")
        .and_then(Value::as_bytes)
        .ok_or(PasskeyError::Malformed("no authenticator data"))?;
    let ad = split_auth_data(auth)?;
    check_flags(rp, &ad, require_uv)?;
    if ad.flags & FLAG_AT == 0 {
        return Err(PasskeyError::Malformed(
            "no credential in authenticator data",
        ));
    }
    // aaguid (16), credential id length (2), credential id, COSE key.
    let rest = ad.rest;
    if rest.len() < 18 {
        return Err(PasskeyError::Malformed("credential data is too short"));
    }
    let id_len = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
    if id_len == 0 || id_len > 1023 || rest.len() < 18 + id_len {
        return Err(PasskeyError::Malformed("bad credential id length"));
    }
    let credential_id = rest[18..18 + id_len].to_vec();
    let (cose, used) = cbor::parse_prefix(&rest[18 + id_len..]).map_err(PasskeyError::Malformed)?;
    if ad.flags & FLAG_ED == 0 && 18 + id_len + used != rest.len() {
        return Err(PasskeyError::Malformed("trailing authenticator data"));
    }
    let int = |k: i64| cose.get(&Value::Int(k));
    if int(1).and_then(Value::as_int) != Some(2)
        || int(3).and_then(Value::as_int) != Some(ALG_ES256)
        || int(-1).and_then(Value::as_int) != Some(1)
    {
        return Err(PasskeyError::Rejected(
            "only ES256 (P-256) keys are supported",
        ));
    }
    let coord = |k: i64| {
        int(k)
            .and_then(Value::as_bytes)
            .filter(|b| b.len() == 32)
            .ok_or(PasskeyError::Malformed("bad public key coordinate"))
    };
    let mut point = vec![4u8];
    point.extend_from_slice(coord(-2)?);
    point.extend_from_slice(coord(-3)?);
    VerifyingKey::from_sec1_bytes(&point)
        .map_err(|_| PasskeyError::Malformed("the public key is not on the curve"))?;
    Ok(Registered {
        credential_id,
        alg: ALG_ES256,
        public_key: point,
        sign_count: ad.count,
        user_verified: ad.flags & FLAG_UV != 0,
    })
}

/// Verifies an assertion (`navigator.credentials.get`) answer against the
/// stored key and signature counter.
pub fn verify_assertion(
    rp: &Rp,
    challenge: &[u8],
    a: &Assertion<'_>,
    alg: i64,
    public_key: &[u8],
    stored_count: u32,
    require_uv: bool,
) -> R<Verified> {
    check_client_data(rp, Kind::Assert, challenge, a.client_data_json)?;
    if a.authenticator_data.len() > MAX_ASSERTION_DATA {
        return Err(PasskeyError::Malformed("authenticator data is too large"));
    }
    let ad = split_auth_data(a.authenticator_data)?;
    check_flags(rp, &ad, require_uv)?;
    if alg != ALG_ES256 {
        return Err(PasskeyError::Rejected("unsupported key algorithm"));
    }
    let vk = VerifyingKey::from_sec1_bytes(public_key)
        .map_err(|_| PasskeyError::Rejected("the stored key is unusable"))?;
    let sig = Signature::from_der(a.signature)
        .map_err(|_| PasskeyError::Malformed("the signature is not DER"))?;
    let mut msg = a.authenticator_data.to_vec();
    msg.extend_from_slice(&Sha256::digest(a.client_data_json));
    vk.verify(&msg, &sig)
        .map_err(|_| PasskeyError::Rejected("the signature does not verify"))?;
    // A counter that is in use must move forward: a clone replays an old one.
    if (ad.count != 0 || stored_count != 0) && ad.count <= stored_count {
        return Err(PasskeyError::Rejected(
            "the signature counter did not increase (cloned authenticator?)",
        ));
    }
    Ok(Verified {
        sign_count: ad.count,
        user_verified: ad.flags & FLAG_UV != 0,
    })
}

// ------------------------------------------------------------ challenges

/// Every challenge slot is taken by a live challenge.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy;

/// Storage kind of the rows holding challenges.
const STATE_KIND: &str = "passkey";

/// Outstanding challenges: one per purpose and binding (browser session or
/// user and device), each answerable once within [`CHALLENGE_TTL_US`]. They
/// are rows of the organisation's database, so they survive a restart; the
/// housekeeping job removes the expired ones.
#[derive(Clone)]
pub struct Challenges {
    store: Option<std::sync::Arc<dyn crate::store::Storage>>,
}

impl Challenges {
    pub fn new(store: Option<std::sync::Arc<dyn crate::store::Storage>>) -> Self {
        Self { store }
    }

    /// A fresh challenge for `binding`, replacing an earlier one of the same
    /// binding. If every slot is held by a live challenge the request is
    /// refused ([`Busy`]) rather than evicting somebody's challenge.
    pub fn issue(&self, kind: Kind, binding: &str, now_us: u64) -> Result<Vec<u8>, Busy> {
        let store = self.store.as_ref().ok_or(Busy)?;
        let c = super::tokens::random_bytes(32);
        let stored = crate::store::sql(&**store)
            .auth_state_put(
                STATE_KIND,
                &key(kind, binding),
                &URL_SAFE_NO_PAD.encode(&c),
                now_us + CHALLENGE_TTL_US,
                CHALLENGE_CAP,
            )
            .map_err(|_| Busy)?;
        stored.then_some(c).ok_or(Busy)
    }

    /// [`issue`](Self::issue) on the blocking pool: the write must not run on
    /// an async worker thread.
    pub async fn issue_async(
        &self,
        kind: Kind,
        binding: &str,
        now_us: u64,
    ) -> Result<Vec<u8>, Busy> {
        let (this, binding) = (self.clone(), binding.to_owned());
        tokio::task::spawn_blocking(move || this.issue(kind, &binding, now_us))
            .await
            .unwrap_or(Err(Busy))
    }

    /// [`take`](Self::take) on the blocking pool.
    pub async fn take_async(&self, kind: Kind, binding: &str, now_us: u64) -> Option<Vec<u8>> {
        let (this, binding) = (self.clone(), binding.to_owned());
        tokio::task::spawn_blocking(move || this.take(kind, &binding, now_us))
            .await
            .ok()
            .flatten()
    }

    /// Takes the challenge: it cannot be used again, answered or not.
    pub fn take(&self, kind: Kind, binding: &str, now_us: u64) -> Option<Vec<u8>> {
        let store = self.store.as_ref()?;
        let v = crate::store::sql(&**store)
            .auth_state_take(STATE_KIND, &key(kind, binding), now_us)
            .ok()??;
        URL_SAFE_NO_PAD.decode(v).ok()
    }

    /// Live challenges held.
    pub fn len(&self, now_us: u64) -> usize {
        self.store.as_ref().map_or(0, |s| {
            crate::store::sql(&**s)
                .auth_state_len(STATE_KIND, now_us)
                .unwrap_or(0)
        })
    }

    pub fn is_empty(&self, now_us: u64) -> bool {
        self.len(now_us) == 0
    }
}

fn key(kind: Kind, binding: &str) -> String {
    format!(
        "{}:{binding}",
        if kind == Kind::Register { "r" } else { "a" }
    )
}
