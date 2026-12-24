//! Verification of a JWT from an outside issuer (research spike).
//!
//! The pure parts ([`parse`], [`verify`], [`check_claims`], [`Replay`]) do no
//! IO. [`Agents`] adds the guarded fetch of the issuer's keys.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::signature;
use serde_json::{Map, Value};

use crate::previews::fetch::Kind;
use crate::state::AppState;

pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
const MAX_LIFETIME_S: u64 = 3600;
const LEEWAY_S: u64 = 60;
const MAX_ISSUERS: usize = 32;
const JWKS_TTL_US: u64 = 600 * 1_000_000;
const REFETCH_GAP_US: u64 = 60 * 1_000_000;
const MAX_REPLAY: usize = 10_000;

/// Why a token was refused; the text goes to the security log only.
pub type Refusal = &'static str;

/// A token whose shape is fine and whose signature is not yet checked.
pub struct Unverified {
    pub alg: &'static str,
    pub kid: String,
    pub claims: Map<String, Value>,
    signing_input: String,
    signature: Vec<u8>,
}

impl Unverified {
    pub fn issuer(&self) -> Option<&str> {
        self.claims.get("iss").and_then(Value::as_str)
    }
}

fn object(part: &str) -> Result<Map<String, Value>, Refusal> {
    let bytes = B64.decode(part).map_err(|_| "base64")?;
    serde_json::from_slice(&bytes).map_err(|_| "json")
}

pub fn parse(token: &str) -> Result<Unverified, Refusal> {
    if token.len() > MAX_TOKEN_BYTES {
        return Err("too large");
    }
    let (signing_input, sig) = token.rsplit_once('.').ok_or("shape")?;
    let (header, payload) = signing_input.split_once('.').ok_or("shape")?;
    let header = object(header)?;
    let alg = match header.get("alg").and_then(Value::as_str) {
        Some("RS256") => "RS256",
        Some("ES256") => "ES256",
        _ => return Err("alg"),
    };
    if header.contains_key("crit") {
        return Err("crit");
    }
    let kid = header.get("kid").and_then(Value::as_str).ok_or("kid")?;
    Ok(Unverified {
        alg,
        kid: kid.to_owned(),
        claims: object(payload)?,
        signing_input: signing_input.to_owned(),
        signature: B64.decode(sig).map_err(|_| "base64")?,
    })
}

fn member(jwk: &Value, name: &str) -> Result<Vec<u8>, Refusal> {
    let text = jwk.get(name).and_then(Value::as_str).ok_or("jwk")?;
    B64.decode(text).map_err(|_| "jwk")
}

/// Checks the signature with `jwk`. The key's type decides the algorithm; the
/// header must agree with it.
pub fn verify(token: &Unverified, jwk: &Value) -> Result<(), Refusal> {
    let text = |name: &str| jwk.get(name).and_then(Value::as_str);
    let alg = match (text("kty"), text("crv")) {
        (Some("RSA"), _) => "RS256",
        (Some("EC"), Some("P-256")) => "ES256",
        _ => return Err("key type"),
    };
    if token.alg != alg || text("alg").is_some_and(|a| a != alg) {
        return Err("alg is not the key's");
    }
    if text("use").is_some_and(|u| u != "sig") {
        return Err("key use");
    }
    let msg = token.signing_input.as_bytes();
    let ok = if alg == "RS256" {
        let (n, e) = (member(jwk, "n")?, member(jwk, "e")?);
        let zeros = n.iter().take_while(|b| **b == 0).count();
        let n = &n[zeros..];
        let bits = n
            .first()
            .map_or(0, |b| n.len() * 8 - b.leading_zeros() as usize);
        if bits < 2048 {
            return Err("rsa key too small");
        }
        signature::RsaPublicKeyComponents { n, e: &e[..] }.verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            msg,
            &token.signature,
        )
    } else {
        let mut point = vec![4];
        point.extend(member(jwk, "x")?);
        point.extend(member(jwk, "y")?);
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
            .verify(msg, &token.signature)
    };
    ok.map_err(|_| "signature")
}

/// What a verified token says.
#[derive(Debug)]
pub struct Verified {
    pub issuer: String,
    pub sub: String,
    /// The single-use key: the `jti`, else a hash of what was signed.
    pub replay_key: String,
    pub expires_s: u64,
    pub claims: Map<String, Value>,
}

/// The claim rules, for a token whose signature [`verify`] accepted.
pub fn check_claims(token: Unverified, audience: &str, now_s: u64) -> Result<Verified, Refusal> {
    let c = &token.claims;
    let time = |name: &str| {
        c.get(name)
            .map(|v| v.as_f64().map(|f| f as u64).ok_or("time"))
    };
    let exp = time("exp").ok_or("no exp")??;
    let iat = time("iat").ok_or("no iat")??;
    if exp.saturating_add(LEEWAY_S) <= now_s {
        return Err("expired");
    }
    if iat > now_s + LEEWAY_S
        || time("nbf")
            .transpose()?
            .is_some_and(|n| n > now_s + LEEWAY_S)
    {
        return Err("not yet valid");
    }
    if exp.saturating_sub(iat) > MAX_LIFETIME_S {
        return Err("lifetime");
    }
    let aud = match c.get("aud") {
        Some(Value::String(a)) => a == audience,
        Some(Value::Array(a)) => a.iter().any(|a| a.as_str() == Some(audience)),
        _ => false,
    };
    if !aud {
        return Err("aud");
    }
    let sub = c.get("sub").and_then(Value::as_str).ok_or("sub")?;
    if sub.is_empty() || sub.chars().count() > 255 {
        return Err("sub");
    }
    let issuer = token.issuer().ok_or("iss")?.to_owned();
    // The signing input, not the whole token: an ECDSA signature has a second
    // valid form, which would otherwise pass as another token.
    let replay_key = match c.get("jti") {
        Some(j) => format!("jti:{issuer}\n{}", j.as_str().ok_or("jti")?),
        None => crate::auth::tokens::sha256_hex(&token.signing_input),
    };
    Ok(Verified {
        sub: sub.to_owned(),
        issuer,
        replay_key,
        expires_s: exp + LEEWAY_S,
        claims: token.claims,
    })
}

/// Used tokens until they expire. In memory: a restart or a second server
/// instance forgets them. Full means refused.
#[derive(Default)]
pub struct Replay(HashMap<(String, String), u64>);

impl Replay {
    pub fn take(
        &mut self,
        org: &str,
        key: &str,
        expires_s: u64,
        now_s: u64,
    ) -> Result<(), Refusal> {
        if self.0.len() >= MAX_REPLAY {
            self.0.retain(|_, e| *e > now_s);
        }
        let k = (org.to_owned(), key.to_owned());
        if self.0.get(&k).is_some_and(|e| *e > now_s) {
            return Err("replayed");
        }
        if self.0.len() >= MAX_REPLAY {
            return Err("replay store full");
        }
        self.0.insert(k, expires_s);
        Ok(())
    }
}

#[derive(Clone)]
struct Jwks {
    keys: Vec<Value>,
    fetched_us: u64,
    refetched_us: Option<u64>,
}

impl Jwks {
    fn key(&self, kid: &str) -> Option<Value> {
        self.keys
            .iter()
            .find(|k| k.get("kid").and_then(Value::as_str) == Some(kid))
            .cloned()
    }
}

/// The in-memory state of agent sign-in.
#[derive(Default)]
pub struct Agents {
    jwks: Mutex<HashMap<String, Jwks>>,
    pub replay: Mutex<Replay>,
    /// Held over every read-modify-write of the settings and over the creation
    /// of a rule's bot. One process only.
    pub settings: tokio::sync::Mutex<()>,
}

async fn get_json(st: &AppState, url: &str) -> Result<Value, Refusal> {
    let https = url.starts_with("https://");
    if !https && !(st.config.deliveries.allow_http && url.starts_with("http://")) {
        return Err("scheme");
    }
    let got = crate::automation::deliver::fetcher(st)
        .fetch(url, Kind::Json)
        .await
        .map_err(|_| "fetch")?;
    serde_json::from_slice(&got.body).map_err(|_| "issuer json")
}

async fn discover(st: &AppState, issuer: &str) -> Result<Vec<Value>, Refusal> {
    let base = issuer.trim_end_matches('/');
    let doc = get_json(st, &format!("{base}/.well-known/openid-configuration")).await?;
    if doc.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err("discovery issuer");
    }
    let uri = doc
        .get("jwks_uri")
        .and_then(Value::as_str)
        .ok_or("jwks_uri")?;
    let mut set = get_json(st, uri).await?;
    match set.get_mut("keys").map(Value::take) {
        Some(Value::Array(keys)) => Ok(keys),
        _ => Err("jwks"),
    }
}

impl Agents {
    /// The key `kid` of `issuer`. The caller has already checked that the
    /// issuer is allowed: this is the only place that connects to it.
    pub async fn key(&self, st: &AppState, issuer: &str, kid: &str) -> Result<Value, Refusal> {
        let now = st.clock.now_us();
        let lock = || self.jwks.lock().unwrap_or_else(|p| p.into_inner());
        let mut refetched_us = None;
        {
            let mut cache = lock();
            if let Some(c) = cache.get_mut(issuer)
                && now < c.fetched_us + JWKS_TTL_US
            {
                if let Some(k) = c.key(kid) {
                    return Ok(k);
                }
                if c.refetched_us.is_some_and(|t| now < t + REFETCH_GAP_US) {
                    return Err("unknown kid");
                }
                c.refetched_us = Some(now);
                refetched_us = Some(now);
            }
        }
        let fresh = Jwks {
            keys: discover(st, issuer).await?,
            fetched_us: now,
            refetched_us,
        };
        let key = fresh.key(kid);
        let mut cache = lock();
        if cache.len() >= MAX_ISSUERS
            && !cache.contains_key(issuer)
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, c)| c.fetched_us)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(issuer.to_owned(), fresh);
        key.ok_or("unknown kid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_short_rsa_key_is_refused_before_its_signature() {
        let part = |v: Value| B64.encode(v.to_string());
        let token = format!(
            "{}.{}.AAAA",
            part(json!({ "alg": "RS256", "kid": "k" })),
            part(json!({}))
        );
        let jwk = json!({ "kty": "RSA", "n": B64.encode([0xff; 255]), "e": "AQAB" });
        assert_eq!(
            verify(&parse(&token).unwrap(), &jwk),
            Err("rsa key too small")
        );
    }
}
