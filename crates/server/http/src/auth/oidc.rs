//! Verification of a token signed by an outside OIDC issuer. Knows nothing of
//! who the token is for: it says what a listed issuer vouched for.
//!
//! The signature, `exp`, `nbf` and `aud` are checked by `jsonwebtoken`; this
//! module adds what that library leaves out, and the issuer's keys. It keeps
//! no record of used tokens: the caller does, with [`Verified::token_key`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, get_current_timestamp};
use serde_json::{Map, Value};

use crate::auth::tokens::sha256_hex;
use crate::previews::fetch::{Fetcher, Kind};
use crate::state::AppState;

/// Longest token read at all.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// How far an issuer's clock may be from ours.
const LEEWAY_S: u64 = 60;
const MIN_RSA_BITS: usize = 2048;
const MAX_RSA_BITS: usize = 8192;
const MAX_RSA_EXPONENT_CHARS: usize = 16;
const MAX_SUB_CHARS: usize = 255;
/// Issuers whose keys are kept in memory, for all workspaces together; the
/// least recently used goes first. Far above the 32 one workspace may list, so
/// that one cannot push out the keys of the others.
const MAX_ISSUERS: usize = 1024;
/// Keys kept of one issuer, and the longest `kid`.
const MAX_KEYS: usize = 32;
const MAX_KID_BYTES: usize = 256;
/// How long fetched keys are used.
const KEYS_TTL_US: u64 = 600 * 1_000_000;
/// No second fetch for this long, whatever key a token names.
const REFETCH_GAP_US: u64 = 60 * 1_000_000;
/// The same after a fetch that failed.
const RETRY_GAP_US: u64 = 10 * 1_000_000;

/// Why a token was refused. For the security log, never for the caller.
pub type Refusal = &'static str;

/// An issuer the server trusts, and how far.
#[derive(Clone, Debug)]
pub struct IssuerPolicy {
    /// Compared exactly with the `iss` of a token.
    pub url: String,
    /// Longest accepted `exp - iat`.
    pub max_lifetime_s: u64,
    /// Uploaded keys (a JWK set). When given, nothing is ever fetched.
    pub jwks: Option<Value>,
}

/// What a verified token says.
#[derive(Clone, Debug)]
pub struct Verified {
    pub issuer: String,
    pub sub: String,
    /// The same for every form of one token: remember it to accept a token once.
    pub token_key: String,
    /// The first second at which the token is refused as expired.
    pub expires_s: u64,
    pub claims: Map<String, Value>,
}

/// One part of a token as a JSON object.
fn object(part: &str) -> Result<Map<String, Value>, Refusal> {
    let bytes = B64.decode(part).map_err(|_| "base64")?;
    serde_json::from_slice(&bytes).map_err(|_| "json")
}

/// The header, the claims and the signing input of a token, none verified.
fn split(token: &str) -> Result<(&str, &str, &str), Refusal> {
    if token.len() > MAX_TOKEN_BYTES {
        return Err("too large");
    }
    let (input, _) = token.rsplit_once('.').ok_or("shape")?;
    let (header, claims) = input.split_once('.').ok_or("shape")?;
    if claims.contains('.') {
        return Err("shape");
    }
    Ok((header, claims, input))
}

/// The issuer a token names, to find its policy. Proves nothing.
pub fn unverified_issuer(token: &str) -> Result<String, Refusal> {
    let (_, claims, _) = split(token)?;
    match object(claims)?.remove("iss") {
        Some(Value::String(iss)) => Ok(iss),
        _ => Err("iss"),
    }
}

/// A public key and the one algorithm it is used with.
type Key = (Algorithm, DecodingKey);

fn decoding_key(jwk: &Value) -> Result<Key, Refusal> {
    let text = |name: &str| jwk.get(name).and_then(Value::as_str);
    let member = |name: &str| text(name).ok_or("key");
    let (alg, name) = match (text("kty"), text("crv")) {
        (Some("RSA"), _) => (Algorithm::RS256, "RS256"),
        (Some("EC"), Some("P-256")) => (Algorithm::ES256, "ES256"),
        _ => return Err("key type"),
    };
    if text("alg").is_some_and(|a| a != name) {
        return Err("alg is not the key's");
    }
    if text("use").is_some_and(|u| u != "sig") {
        return Err("key use");
    }
    let key = if alg == Algorithm::RS256 {
        let n = B64.decode(member("n")?).map_err(|_| "key")?;
        // The encoded length too: the library's work grows with it, leading
        // zeros included. One zero is a common way to write the number.
        if n.len() > MAX_RSA_BITS / 8 + 1 || member("e")?.len() > MAX_RSA_EXPONENT_CHARS {
            return Err("rsa key too large");
        }
        let zeros = n.iter().take_while(|b| **b == 0).count();
        let bits = n
            .get(zeros)
            .map_or(0, |b| (n.len() - zeros) * 8 - b.leading_zeros() as usize);
        if bits < MIN_RSA_BITS {
            return Err("rsa key too small");
        }
        if bits > MAX_RSA_BITS {
            return Err("rsa key too large");
        }
        DecodingKey::from_rsa_components(member("n")?, member("e")?)
    } else {
        for name in ["x", "y"] {
            if B64.decode(member(name)?).map_err(|_| "key")?.len() != 32 {
                return Err("key");
            }
        }
        DecodingKey::from_ec_components(member("x")?, member("y")?)
    };
    Ok((alg, key.map_err(|_| "key")?))
}

fn refusal(e: &jsonwebtoken::errors::Error) -> Refusal {
    match e.kind() {
        ErrorKind::ExpiredSignature => "expired",
        ErrorKind::ImmatureSignature => "not yet valid",
        ErrorKind::InvalidAudience => "aud",
        ErrorKind::InvalidIssuer => "issuer",
        ErrorKind::InvalidSignature => "signature",
        ErrorKind::InvalidAlgorithm => "alg",
        ErrorKind::MissingRequiredClaim(_) => "claim missing",
        ErrorKind::InvalidClaimFormat(_) => "claim format",
        ErrorKind::InvalidEcdsaKey | ErrorKind::InvalidRsaKey(_) | ErrorKind::InvalidKeyFormat => {
            "key"
        }
        _ => "malformed",
    }
}

/// A time claim in whole seconds, rounded as `jsonwebtoken` does.
fn seconds(claims: &Map<String, Value>, name: &'static str) -> Result<u64, Refusal> {
    let v = claims.get(name).ok_or(name)?;
    v.as_u64()
        .or_else(|| {
            v.as_f64()
                .filter(|f| (0.0..u64::MAX as f64).contains(f))
                .map(|f| f.round() as u64)
        })
        .ok_or(name)
}

fn kid_of(jwk: &Value) -> Option<&str> {
    jwk.get("kid").and_then(Value::as_str)
}

/// The first usable key `kid` of a JWK set, else why the first one is not.
fn find(keys: &[Value], kid: &str) -> Result<Key, Refusal> {
    let mut why = None;
    for jwk in keys.iter().filter(|k| kid_of(k) == Some(kid)) {
        match decoding_key(jwk) {
            Ok(key) => return Ok(key),
            Err(e) => why = why.or(Some(e)),
        }
    }
    Err(why.unwrap_or("unknown kid"))
}

fn keys_of(set: &Value) -> Result<&[Value], Refusal> {
    match set.get("keys") {
        Some(Value::Array(keys)) => Ok(keys),
        _ => Err("jwks"),
    }
}

/// HTTPS, or plain HTTP where `http` allows it.
fn check_scheme(url: &str, http: bool) -> Result<(), Refusal> {
    if url.starts_with("https://") || (http && url.starts_with("http://")) {
        Ok(())
    } else {
        Err("scheme")
    }
}

/// Where the discovery document of `issuer` says its keys are.
fn jwks_uri<'a>(doc: &'a Value, issuer: &str, http: bool) -> Result<&'a str, Refusal> {
    if doc.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err("discovery issuer");
    }
    let uri = doc
        .get("jwks_uri")
        .and_then(Value::as_str)
        .ok_or("jwks_uri")?;
    // An HTTPS issuer never hands out its keys over plain HTTP.
    check_scheme(uri, http && issuer.starts_with("http://"))?;
    Ok(uri)
}

async fn get_json(fetcher: &Fetcher, url: &str) -> Result<Value, Refusal> {
    let got = fetcher.fetch(url, Kind::Json).await.map_err(|_| "fetch")?;
    serde_json::from_slice(&got.body).map_err(|_| "issuer json")
}

/// The usable published keys of `issuer`, found through its discovery document.
async fn discover(
    fetcher: &Fetcher,
    issuer: &str,
    http: bool,
) -> Result<Vec<(String, Key)>, Refusal> {
    check_scheme(issuer, http)?;
    let base = issuer.trim_end_matches('/');
    let doc = get_json(fetcher, &format!("{base}/.well-known/openid-configuration")).await?;
    let set = get_json(fetcher, jwks_uri(&doc, issuer, http)?).await?;
    Ok(keys_of(&set)?
        .iter()
        .filter_map(|jwk| {
            let kid = kid_of(jwk).filter(|k| k.len() <= MAX_KID_BYTES)?;
            Some((kid.to_owned(), decoding_key(jwk).ok()?))
        })
        .take(MAX_KEYS)
        .collect())
}

/// The keys fetched from one issuer.
#[derive(Default)]
struct Keys {
    keys: Vec<(String, Key)>,
    /// The keys are used until then.
    good_until_us: u64,
    /// The issuer is not asked again before then.
    quiet_until_us: u64,
}

#[derive(Default)]
struct Slot {
    keys: Mutex<Keys>,
    /// Held during a fetch, so tokens that arrive together share it. Tokens
    /// signed with a key at hand do not wait for it.
    fetching: Arc<tokio::sync::Mutex<()>>,
}

impl Slot {
    fn keys(&self) -> MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The answer for `kid` that needs no fetch, if there is one.
    fn known(&self, kid: &str, now_us: u64) -> Option<Result<Key, Refusal>> {
        let c = self.keys();
        let good = now_us < c.good_until_us;
        if good && let Some((_, key)) = c.keys.iter().find(|(k, _)| k == kid) {
            return Some(Ok(key.clone()));
        }
        (now_us < c.quiet_until_us).then_some(Err(if good { "unknown kid" } else { "issuer keys" }))
    }
}

struct Entry {
    slot: Arc<Slot>,
    used_us: u64,
}

/// Verifies tokens and keeps the keys of their issuers.
#[derive(Default)]
pub struct Verifier {
    issuers: Mutex<HashMap<String, Entry>>,
}

impl Verifier {
    /// Checks `token` against `issuer`, for the server at `audience`. The
    /// caller chose `issuer` from its list, by [`unverified_issuer`]; a token
    /// that names another one is refused before any request.
    pub async fn verify(
        &self,
        st: &AppState,
        issuer: &IssuerPolicy,
        audience: &str,
        token: &str,
    ) -> Result<Verified, Refusal> {
        if unverified_issuer(token)? != issuer.url {
            return Err("issuer");
        }
        let (header, _, signing_input) = split(token)?;
        let header = object(header)?;
        if !matches!(
            header.get("alg").and_then(Value::as_str),
            Some("RS256" | "ES256")
        ) {
            return Err("alg");
        }
        if header.contains_key("crit") {
            return Err("crit");
        }
        let kid = header.get("kid").and_then(Value::as_str).ok_or("kid")?;
        let (alg, key) = match &issuer.jwks {
            Some(set) => find(keys_of(set)?, kid)?,
            None => self.key(st, &issuer.url, kid).await?,
        };

        // The key's algorithm only, whatever the header says.
        let mut rules = Validation::new(alg);
        rules.leeway = LEEWAY_S;
        rules.validate_nbf = true;
        rules.set_audience(&[audience]);
        rules.set_issuer(&[&issuer.url]);
        rules.set_required_spec_claims(&["exp", "aud", "iss", "sub"]);
        let claims = decode::<Map<String, Value>>(token, &key, &rules)
            .map_err(|e| match e.kind() {
                ErrorKind::InvalidAlgorithm => "alg is not the key's",
                _ => refusal(&e),
            })?
            .claims;

        let (exp, iat) = (seconds(&claims, "exp")?, seconds(&claims, "iat")?);
        // The library's clock, so that one clock judges every time claim.
        if iat > get_current_timestamp() + LEEWAY_S {
            return Err("not yet valid");
        }
        if exp.saturating_sub(iat) > issuer.max_lifetime_s {
            return Err("lifetime");
        }
        let sub = claims.get("sub").and_then(Value::as_str).ok_or("sub")?;
        if sub.is_empty() || sub.chars().count() > MAX_SUB_CHARS {
            return Err("sub");
        }
        // Without a `jti`, what was signed and not the whole token: an ES256
        // signature has a second valid form, which would pass as another token.
        let token_key = match claims.get("jti") {
            Some(Value::String(jti)) => sha256_hex(&format!("{}\n{jti}", issuer.url)),
            Some(_) => return Err("jti"),
            None => sha256_hex(signing_input),
        };
        Ok(Verified {
            issuer: issuer.url.clone(),
            sub: sub.to_owned(),
            token_key,
            expires_s: exp.saturating_add(LEEWAY_S + 1),
            claims,
        })
    }

    /// The key `kid` of `issuer`: the only place that connects to an issuer.
    async fn key(&self, st: &AppState, issuer: &str, kid: &str) -> Result<Key, Refusal> {
        let slot = self.slot(issuer, st.clock.now_us())?;
        if let Some(known) = slot.known(kid, st.clock.now_us()) {
            return known;
        }
        let turn = slot.fetching.clone().lock_owned().await;
        if let Some(known) = slot.known(kid, st.clock.now_us()) {
            return known;
        }
        // A task of its own: a caller that goes away does not stop the fetch,
        // so what it found, and the gap after it, are always kept.
        let (clock, fetcher) = (st.clock.clone(), crate::automation::deliver::fetcher(st));
        let http = st.config.deliveries.allow_http;
        let (into, issuer) = (slot.clone(), issuer.to_owned());
        tokio::spawn(async move {
            let _turn = turn;
            let started = clock.now_us();
            let got = discover(&fetcher, &issuer, http).await;
            // The gaps count from the end of the fetch, however long it took.
            let now = clock.now_us();
            let mut c = into.keys();
            match got {
                Ok(keys) => {
                    *c = Keys {
                        keys,
                        good_until_us: started + KEYS_TTL_US,
                        quiet_until_us: now + REFETCH_GAP_US,
                    };
                    Ok(())
                }
                Err(e) => {
                    c.quiet_until_us = now + RETRY_GAP_US;
                    Err(e)
                }
            }
        })
        .await
        .map_err(|_| "fetch")??;
        slot.known(kid, st.clock.now_us())
            .unwrap_or(Err("issuer keys"))
    }

    fn slot(&self, issuer: &str, now_us: u64) -> Result<Arc<Slot>, Refusal> {
        let mut all = self.issuers.lock().unwrap_or_else(|p| p.into_inner());
        if all.len() >= MAX_ISSUERS && !all.contains_key(issuer) {
            // Never one in use or one not to be asked yet: forgetting it would
            // allow another request at once.
            let oldest = all
                .iter()
                .filter(|(_, e)| {
                    Arc::strong_count(&e.slot) == 1 && now_us >= e.slot.keys().quiet_until_us
                })
                .min_by_key(|(_, e)| e.used_us)
                .map(|(k, _)| k.clone())
                .ok_or("too many issuers")?;
            all.remove(&oldest);
        }
        let entry = all.entry(issuer.to_owned()).or_insert_with(|| Entry {
            slot: Arc::default(),
            used_us: now_us,
        });
        entry.used_us = now_us;
        Ok(entry.slot.clone())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keys_come_over_https() {
        let doc = |iss: &str, uri: &str| json!({ "issuer": iss, "jwks_uri": uri });
        for (iss, uri, http, want) in [
            ("https://i.example", "https://k.example", false, Ok(())),
            (
                "https://i.example",
                "http://k.example",
                false,
                Err("scheme"),
            ),
            // Allowing plain HTTP does not weaken an HTTPS issuer.
            ("https://i.example", "http://k.example", true, Err("scheme")),
            ("http://i.example", "http://k.example", true, Ok(())),
            ("http://i.example", "http://k.example", false, Err("scheme")),
            ("https://i.example", "file:///etc/keys", true, Err("scheme")),
        ] {
            let got = jwks_uri(&doc(iss, uri), iss, http).map(|_| ());
            assert_eq!(got, want, "{iss} {uri} {http}");
        }
    }

    #[test]
    fn a_full_cache_forgets_the_oldest_idle_issuer() {
        let v = Verifier::default();
        let name = |n: usize| format!("https://{n}.example");
        for n in 0..MAX_ISSUERS {
            v.slot(&name(n), 100 + n as u64).unwrap();
        }
        let has = |n: usize| v.issuers.lock().unwrap().contains_key(&name(n));
        // The oldest is in use and the next one is not to be asked yet.
        let held = v.issuers.lock().unwrap()[&name(0)].slot.clone();
        v.issuers.lock().unwrap()[&name(1)]
            .slot
            .keys()
            .quiet_until_us = u64::MAX;
        v.slot("https://new.example", 5000).unwrap();
        assert!(has(0) && has(1) && !has(2) && has(3));
        drop(held);

        for e in v.issuers.lock().unwrap().values() {
            e.slot.keys().quiet_until_us = u64::MAX;
        }
        let r = v.slot("https://other.example", 5001).err();
        assert_eq!(r, Some("too many issuers"));
        v.slot(&name(0), 5001).expect("one already kept");
    }
}
