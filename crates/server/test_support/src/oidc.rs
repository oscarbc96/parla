//! An outside OIDC issuer for tests: signing keys, tokens, and a receiver that
//! serves the discovery document and the published keys.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::rand::SystemRandom;
use ring::signature::{self, KeyPair as _};
use serde_json::{Value, json};

use super::auto::{Answer, Hit, Receiver, start_receiver_slow};

/// The key id [`issuer`] publishes.
pub const KID: &str = "k1";

/// The time token claims are checked against (the system's, not the server's
/// manual clock).
pub fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// One base64url part of a token.
pub fn part(v: &Value) -> String {
    B64.encode(serde_json::to_vec(v).unwrap())
}

pub enum Signer {
    Es(signature::EcdsaKeyPair),
    Rs(signature::RsaKeyPair),
}

impl Signer {
    pub fn es() -> Self {
        let rng = SystemRandom::new();
        let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let doc = signature::EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Self::Es(signature::EcdsaKeyPair::from_pkcs8(alg, doc.as_ref(), &rng).unwrap())
    }

    /// An RSA key of 2048 bits made at test time by `openssl`, never committed.
    pub fn rs() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("k.der");
        let made = std::process::Command::new("openssl")
            .args(["genpkey", "-algorithm", "RSA", "-pkeyopt"])
            .args(["rsa_keygen_bits:2048", "-outform", "DER", "-out"])
            .arg(&out)
            .output()
            .expect("openssl is installed");
        assert!(made.status.success(), "openssl genpkey failed");
        let der = std::fs::read(&out).unwrap();
        Self::Rs(
            signature::RsaKeyPair::from_pkcs8(&der)
                .or_else(|_| signature::RsaKeyPair::from_der(&der))
                .unwrap(),
        )
    }

    pub fn alg(&self) -> &'static str {
        match self {
            Self::Es(_) => "ES256",
            Self::Rs(_) => "RS256",
        }
    }

    /// The public key as a JWK.
    pub fn jwk(&self, kid: &str) -> Value {
        match self {
            Self::Es(k) => {
                let p = k.public_key().as_ref();
                json!({ "kty": "EC", "crv": "P-256", "kid": kid, "use": "sig",
                    "x": B64.encode(&p[1..33]), "y": B64.encode(&p[33..65]) })
            }
            Self::Rs(k) => {
                let c: signature::RsaPublicKeyComponents<Vec<u8>> = k.public().into();
                json!({ "kty": "RSA", "kid": kid, "n": B64.encode(c.n), "e": B64.encode(c.e) })
            }
        }
    }

    fn sign(&self, msg: &[u8]) -> Vec<u8> {
        let rng = SystemRandom::new();
        match self {
            Self::Es(k) => k.sign(&rng, msg).unwrap().as_ref().to_vec(),
            Self::Rs(k) => {
                let mut out = vec![0; k.public().modulus_len()];
                k.sign(&signature::RSA_PKCS1_SHA256, &rng, msg, &mut out)
                    .unwrap();
                out
            }
        }
    }

    pub fn header(&self, kid: &str) -> Value {
        json!({ "alg": self.alg(), "kid": kid, "typ": "JWT" })
    }

    /// `claims` under `header`, signed with this key whatever the header says.
    pub fn jwt(&self, header: &Value, claims: &Value) -> String {
        let input = format!("{}.{}", part(header), part(claims));
        format!("{input}.{}", B64.encode(self.sign(input.as_bytes())))
    }
}

/// The same ES256 token with `s` of its signature replaced by `n - s`: a
/// second valid form.
pub fn malleate(token: &str) -> String {
    /// The order of P-256.
    const N: [u8; 32] = [
        0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xbc,
        0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
    ];
    let (input, sig) = token.rsplit_once('.').unwrap();
    let mut sig = B64.decode(sig).unwrap();
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let d = i16::from(N[i]) - i16::from(sig[32 + i]) - borrow;
        borrow = i16::from(d < 0);
        sig[32 + i] = d.rem_euclid(256) as u8;
    }
    format!("{input}.{}", B64.encode(sig))
}

pub struct Issuer {
    pub rx: Receiver,
    pub key: Signer,
    pub url: String,
}

impl Issuer {
    /// Valid claims for `sub` and `aud`, five minutes long, with a new `jti`.
    pub fn claims(&self, sub: &str, aud: &str) -> Value {
        let now = now_s();
        json!({ "iss": self.url, "sub": sub, "aud": aud, "iat": now, "exp": now + 300,
            "jti": server_http::auth::tokens::random_token(16) })
    }

    /// `claims` signed with the published key.
    pub fn token(&self, claims: &Value) -> String {
        self.key.jwt(&self.key.header(KID), claims)
    }

    /// How often `path` was asked for.
    pub fn hits(&self, path: &str) -> usize {
        self.rx.hits().iter().filter(|h| h.path == path).count()
    }
}

/// An issuer with an ES256 key.
pub async fn issuer() -> Issuer {
    issuer_with(Signer::es()).await
}

/// An issuer with `key` at the root. `/liar` serves a discovery document that
/// names the root issuer, not itself; `/down` answers 500.
pub async fn issuer_with(key: Signer) -> Issuer {
    issuer_answering(key, Duration::ZERO, |_| None).await
}

/// [`issuer_with`] that takes `delay` for each answer, and answers what `first`
/// gives when it gives something.
pub async fn issuer_answering(
    key: Signer,
    delay: Duration,
    first: impl Fn(&Hit) -> Option<Answer> + Send + Sync + 'static,
) -> Issuer {
    let jwks = json!({ "keys": [key.jwk(KID)] });
    let rx = start_receiver_slow(delay, move |hit| {
        if let Some(answer) = first(hit) {
            return answer;
        }
        let me = format!("http://{}", hit.header("host").unwrap_or_default());
        match hit.path.as_str() {
            "/.well-known/openid-configuration" | "/liar/.well-known/openid-configuration" => {
                Answer::json(&json!({ "issuer": me, "jwks_uri": format!("{me}/jwks") }))
            }
            "/jwks" => Answer::json(&jwks),
            p if p.starts_with("/down/") => Answer::status(500),
            _ => Answer::status(404),
        }
    })
    .await;
    let url = format!("http://127.0.0.1:{}", rx.port);
    Issuer { rx, key, url }
}
