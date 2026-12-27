//! Passkeys. The verifier is exercised with a software authenticator (a
//! P-256 key, authenticator data and signatures built here), then the HTTP
//! surface and the browser sign-in end to end, including the second step of a
//! passkey-only account.

use test_support as common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::accounts::PW;
use common::auth::*;
use common::convs_people::{SEC, clock};
use common::http::{Client, TestServer};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use server_http::auth::cbor;
use server_http::auth::passkey::{
    self, Assertion, CHALLENGE_CAP, CHALLENGE_TTL_US, Challenges, Kind, PasskeyError, Rp,
};
use server_http::auth::totp::{base32_decode, code_at, step_of};
use sha2::{Digest, Sha256};

// ------------------------------------------------------ software authenticator

fn cbor_bytes(b: &[u8]) -> Vec<u8> {
    let mut v = vec![0x59];
    v.extend_from_slice(&(b.len() as u16).to_be_bytes());
    v.extend_from_slice(b);
    v
}

struct Authn {
    key: SigningKey,
    id: Vec<u8>,
    count: u32,
    uv: bool,
}

impl Authn {
    fn new() -> Self {
        let mut k = [0u8; 32];
        getrandom::fill(&mut k).unwrap();
        let mut id = vec![0u8; 16];
        getrandom::fill(&mut id).unwrap();
        Self {
            key: SigningKey::from_slice(&k).unwrap(),
            id,
            count: 0,
            uv: true,
        }
    }

    fn cose(&self) -> Vec<u8> {
        let p = self.key.verifying_key().to_sec1_point(false);
        let mut v = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        v.extend_from_slice(p.x().unwrap());
        v.extend_from_slice(&[0x22, 0x58, 0x20]);
        v.extend_from_slice(p.y().unwrap());
        v
    }

    fn flags(&self, extra: u8) -> u8 {
        0x01 | extra | if self.uv { 0x04 } else { 0 }
    }

    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        json!({ "type": kind, "challenge": B64.encode(challenge), "origin": origin, "crossOrigin": false })
            .to_string()
            .into_bytes()
    }

    /// `(client_data_json, attestation_object)` for the given challenge.
    fn register(&self, rp_id: &str, origin: &str, challenge: &[u8]) -> (Vec<u8>, Vec<u8>) {
        self.register_as("webauthn.create", rp_id, origin, challenge)
    }

    fn register_as(
        &self,
        kind: &str,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
    ) -> (Vec<u8>, Vec<u8>) {
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(self.flags(0x40));
        ad.extend_from_slice(&self.count.to_be_bytes());
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        ad.extend_from_slice(&self.id);
        ad.extend_from_slice(&self.cose());
        let mut obj = vec![0xa3, 0x63];
        obj.extend_from_slice(b"fmt");
        obj.push(0x64);
        obj.extend_from_slice(b"none");
        obj.push(0x67);
        obj.extend_from_slice(b"attStmt");
        obj.push(0xa0);
        obj.push(0x68);
        obj.extend_from_slice(b"authData");
        obj.extend_from_slice(&cbor_bytes(&ad));
        (Self::client_data(kind, challenge, origin), obj)
    }

    /// `(client_data_json, authenticator_data, DER signature)`.
    fn assert(
        &mut self,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.assert_as("webauthn.get", rp_id, origin, challenge)
    }

    fn assert_as(
        &mut self,
        kind: &str,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.count += 1;
        let cdj = Self::client_data(kind, challenge, origin);
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(self.flags(0));
        ad.extend_from_slice(&self.count.to_be_bytes());
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cdj));
        let sig: Signature = self.key.sign(&msg);
        (cdj, ad, sig.to_der().as_bytes().to_vec())
    }
}

fn rp() -> Rp {
    passkey::rp_from_url("https://chat.example.org").unwrap()
}

// ------------------------------------------------------ the verifier

#[test]
fn relying_party_and_secure_context_rules() {
    let r = passkey::rp_from_url("https://chat.example.org/parla").unwrap();
    assert_eq!(r.id, "chat.example.org");
    assert_eq!(r.origin, "https://chat.example.org");
    let r = passkey::rp_from_url("http://127.0.0.1:8085").unwrap();
    assert_eq!(
        (r.id.as_str(), r.origin.as_str()),
        ("127.0.0.1", "http://127.0.0.1:8085")
    );
    assert!(passkey::allowed_for_url("https://chat.example.org"));
    assert!(passkey::allowed_for_url("http://127.0.0.1:1"));
    assert!(passkey::allowed_for_url("http://localhost:1"));
    assert!(passkey::allowed_for_url("http://[::1]:1"));
    assert!(!passkey::allowed_for_url("http://chat.example.org"));
    assert!(!passkey::allowed_for_url("ftp://x"));
    assert!(!passkey::allowed_for_url("nonsense"));
}

#[test]
fn registration_accepts_a_good_none_attestation() {
    let a = Authn::new();
    let (cdj, obj) = a.register(
        "chat.example.org",
        "https://chat.example.org",
        b"challenge-1",
    );
    let r = passkey::verify_registration(&rp(), b"challenge-1", &cdj, &obj, true).unwrap();
    assert_eq!(r.credential_id, a.id);
    assert_eq!(r.alg, -7);
    assert_eq!(r.public_key.len(), 65);
    assert!(r.user_verified);
}

#[test]
fn registration_negatives() {
    let a = Authn::new();
    let ch = b"challenge-1";
    let ok =
        |cdj: &[u8], obj: &[u8], ch: &[u8]| passkey::verify_registration(&rp(), ch, cdj, obj, true);
    let (cdj, obj) = a.register("chat.example.org", "https://chat.example.org", ch);
    assert!(ok(&cdj, &obj, ch).is_ok());
    // Wrong origin.
    let (c, o) = a.register("chat.example.org", "https://evil.example.org", ch);
    assert!(matches!(ok(&c, &o, ch), Err(PasskeyError::Rejected(m)) if m.contains("origin")));
    // Wrong rpId.
    let (c, o) = a.register("evil.example.org", "https://chat.example.org", ch);
    assert!(
        matches!(ok(&c, &o, ch), Err(PasskeyError::Rejected(m)) if m.contains("relying party"))
    );
    // Wrong type.
    let (c, o) = a.register_as(
        "webauthn.get",
        "chat.example.org",
        "https://chat.example.org",
        ch,
    );
    assert!(matches!(ok(&c, &o, ch), Err(PasskeyError::Rejected(m)) if m.contains("type")));
    // Another challenge.
    assert!(
        matches!(ok(&cdj, &obj, b"other"), Err(PasskeyError::Rejected(m)) if m.contains("challenge"))
    );
    // No user verification when it is required.
    let mut weak = Authn::new();
    weak.uv = false;
    let (c, o) = weak.register("chat.example.org", "https://chat.example.org", ch);
    assert!(matches!(ok(&c, &o, ch), Err(PasskeyError::Rejected(m)) if m.contains("verification")));
    assert!(passkey::verify_registration(&rp(), ch, &c, &o, false).is_ok());
    // A format other than `none` is refused.
    let mut other = obj.clone();
    let i = other.windows(4).position(|w| w == b"none").unwrap();
    other[i..i + 4].copy_from_slice(b"fido");
    assert!(ok(&cdj, &other, ch).is_err());
    // Garbage, truncation and trailing bytes.
    assert!(ok(&cdj, &obj[..obj.len() - 3], ch).is_err());
    let mut long = obj.clone();
    long.push(0);
    assert!(ok(&cdj, &long, ch).is_err());
    assert!(ok(b"not json", &obj, ch).is_err());
    assert!(ok(&cdj, &[], ch).is_err());
}

fn registered(a: &Authn) -> passkey::Registered {
    let (cdj, obj) = a.register("chat.example.org", "https://chat.example.org", b"reg");
    passkey::verify_registration(&rp(), b"reg", &cdj, &obj, true).unwrap()
}

fn check(
    reg: &passkey::Registered,
    ch: &[u8],
    parts: &(Vec<u8>, Vec<u8>, Vec<u8>),
    stored: u32,
    uv: bool,
) -> Result<passkey::Verified, PasskeyError> {
    passkey::verify_assertion(
        &rp(),
        ch,
        &Assertion {
            client_data_json: &parts.0,
            authenticator_data: &parts.1,
            signature: &parts.2,
        },
        reg.alg,
        &reg.public_key,
        stored,
        uv,
    )
}

#[test]
fn assertion_accepts_a_good_signature_and_rejects_every_negative() {
    let mut a = Authn::new();
    let reg = registered(&a);
    let (o, id) = ("https://chat.example.org", "chat.example.org");
    let ch = b"assert-1";

    let good = a.assert(id, o, ch);
    let v = check(&reg, ch, &good, 0, true).unwrap();
    assert_eq!(v.sign_count, 1);
    assert!(v.user_verified);

    // Wrong origin.
    let p = a.assert(id, "https://evil.example.org", ch);
    assert!(
        matches!(check(&reg, ch, &p, 1, true), Err(PasskeyError::Rejected(m)) if m.contains("origin"))
    );
    // Wrong rpId.
    let p = a.assert("evil.example.org", o, ch);
    assert!(
        matches!(check(&reg, ch, &p, 2, true), Err(PasskeyError::Rejected(m)) if m.contains("relying party"))
    );
    // Wrong type.
    let p = a.assert_as("webauthn.create", id, o, ch);
    assert!(
        matches!(check(&reg, ch, &p, 3, true), Err(PasskeyError::Rejected(m)) if m.contains("type"))
    );
    // Another challenge (a replay of an old answer against a new challenge).
    let p = a.assert(id, o, ch);
    assert!(check(&reg, b"assert-2", &p, 4, true).is_err());
    // Tampered signature, tampered authenticator data, tampered client data.
    let mut p = a.assert(id, o, ch);
    let n = p.2.len();
    p.2[n - 1] ^= 1;
    assert!(check(&reg, ch, &p, 5, true).is_err());
    let mut p = a.assert(id, o, ch);
    p.1[34] ^= 0xff; // the counter
    assert!(
        matches!(check(&reg, ch, &p, 0, true), Err(PasskeyError::Rejected(m)) if m.contains("signature"))
    );
    let mut p = a.assert(id, o, ch);
    p.0.extend_from_slice(b" ");
    assert!(check(&reg, ch, &p, 0, true).is_err());
    // A signature by another key.
    let mut other = Authn::new();
    let p = other.assert(id, o, ch);
    assert!(check(&reg, ch, &p, 0, true).is_err());
    // Counter regression: the stored counter is ahead or equal.
    let p = a.assert(id, o, ch); // count 8 or so
    let sent = u32::from_be_bytes(p.1[33..37].try_into().unwrap());
    assert!(check(&reg, ch, &p, sent, true).is_err());
    assert!(check(&reg, ch, &p, sent + 10, true).is_err());
    assert!(check(&reg, ch, &p, sent - 1, true).is_ok());
    // Truncated authenticator data.
    let mut p = a.assert(id, o, ch);
    p.1.truncate(20);
    assert!(check(&reg, ch, &p, 0, true).is_err());
}

#[test]
fn counters_that_stay_zero_are_allowed_and_user_verification_is_enforced() {
    let mut a = Authn::new();
    let reg = registered(&a);
    let (o, id) = ("https://chat.example.org", "chat.example.org");
    // An authenticator without a counter signs zero every time.
    let mut p = a.assert(id, o, b"c");
    // Rebuild with a zero counter by hand.
    let mut ad = p.1[..33].to_vec();
    ad.extend_from_slice(&[0, 0, 0, 0]);
    let mut msg = ad.clone();
    msg.extend_from_slice(&Sha256::digest(&p.0));
    let sig: Signature = a.key.sign(&msg);
    p = (p.0, ad, sig.to_der().as_bytes().to_vec());
    assert!(check(&reg, b"c", &p, 0, true).is_ok());
    // Without user verification: accepted only when it is not required.
    a.uv = false;
    let p = a.assert(id, o, b"c");
    assert!(check(&reg, b"c", &p, 0, true).is_err());
    assert!(check(&reg, b"c", &p, 0, false).is_ok());
}

#[test]
fn challenges_are_single_use_short_lived_and_bounded() {
    let f = common::fx();
    let c = Challenges::new(Some(f.s.clone()));
    let now = 1_000_000_000;
    let ch = c.issue(Kind::Assert, "s:abc", now).unwrap();
    assert_eq!(ch.len(), 32);
    // A different purpose or binding finds nothing.
    assert!(c.take(Kind::Register, "s:abc", now).is_none());
    assert!(c.take(Kind::Assert, "s:other", now).is_none());
    assert_eq!(c.take(Kind::Assert, "s:abc", now), Some(ch.clone()));
    assert!(c.take(Kind::Assert, "s:abc", now).is_none(), "single use");
    // Expiry.
    let _ = c.issue(Kind::Assert, "s:abc", now);
    assert!(
        c.take(Kind::Assert, "s:abc", now + CHALLENGE_TTL_US + 1)
            .is_none()
    );
    // A new challenge replaces the old one.
    let first = c.issue(Kind::Assert, "s:abc", now).unwrap();
    let second = c.issue(Kind::Assert, "s:abc", now).unwrap();
    assert_ne!(first, second);
    assert_eq!(c.take(Kind::Assert, "s:abc", now), Some(second));
    // Bounded.
    for i in 0..CHALLENGE_CAP + 50 {
        let _ = c.issue(Kind::Assert, &format!("s:{i}"), now + i as u64);
    }
    assert!(c.len(now) <= CHALLENGE_CAP);
}

#[test]
fn the_cbor_reader_is_bounded_and_strict() {
    assert_eq!(cbor::parse(&[0x18, 0x2a]).unwrap().as_int(), Some(42));
    assert_eq!(cbor::parse(&[0x26]).unwrap().as_int(), Some(-7));
    // Indefinite length, tags and floats are refused.
    assert!(cbor::parse(&[0x9f, 0xff]).is_err());
    assert!(cbor::parse(&[0xc1, 0x01]).is_err());
    assert!(cbor::parse(&[0xf9, 0x3c, 0x00]).is_err());
    // A string that claims more bytes than there are.
    assert!(cbor::parse(&[0x5a, 0xff, 0xff, 0xff, 0xff]).is_err());
    assert!(cbor::parse(&[0x44, 1, 2]).is_err());
    // Deep nesting.
    assert!(cbor::parse(&[0x81; 100]).is_err());
    // Many items.
    let mut big = vec![0x99, 0x01, 0x00];
    big.extend(std::iter::repeat_n(0x01, 256));
    assert!(cbor::parse(&big).is_err());
    // Duplicate keys.
    assert!(cbor::parse(&[0xa2, 0x01, 0x01, 0x01, 0x02]).is_err());
    // Trailing bytes.
    assert!(cbor::parse(&[0x01, 0x01]).is_err());
}

// ------------------------------------------------------ HTTP

fn text(r: &common::http::Resp) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

fn origin(srv: &TestServer) -> String {
    srv.base.clone()
}

/// Registers `a` for the bearer client; returns the response.
async fn register(
    srv: &TestServer,
    c: &common::http::Client,
    a: &Authn,
    name: &str,
) -> common::http::Resp {
    let o = c
        .post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .expect(200)
        .json();
    let ch = dec(&o, "challenge");
    assert_eq!(o["public_key"]["rp"]["id"], host(srv));
    assert_eq!(o["public_key"]["attestation"], "none");
    let (cdj, att) = a.register(&host(srv), &origin(srv), &ch);
    c.post_json(
        "/v1/me/passkeys",
        &json!({
            "id": B64.encode(&a.id),
            "client_data_json": B64.encode(cdj),
            "attestation_object": B64.encode(att),
            "name": name,
        }),
    )
    .await
}

#[tokio::test]
async fn adding_a_passkey_tells_the_owner_by_mail() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mailer = srv.mailer();
    let c = sign_in(&srv, "alice", GOOD_PASSWORD).await.raw(&srv);
    mailer.take();
    register(&srv, &c, &Authn::new(), "Laptop key")
        .await
        .expect(201);
    let sent = mailer.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].to, "alice@example.org");
    assert!(sent[0].subject.contains("passkey"), "{}", sent[0].subject);
    assert!(sent[0].body.contains("Laptop key"));
}

#[tokio::test]
async fn register_list_rename_and_delete() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(&srv);
    let a = Authn::new();
    let r = register(&srv, &c, &a, "Laptop key").await;
    r.expect(201);
    let j = r.json();
    assert_eq!(j["name"], "Laptop key");
    assert_eq!(j["id"], B64.encode(&a.id));
    assert!(j.get("public_key").is_none() && !text(&r).contains("sign_count"));
    let list = c.get("/v1/me/passkeys").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let id = j["id"].as_str().unwrap();
    let r = c
        .patch_json(
            &format!("/v1/me/passkeys/{id}"),
            &json!({ "name": "Work key" }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["name"], "Work key");
    // Another user cannot rename or delete it.
    let bob = srv.client("bob").await;
    bob.patch_json(&format!("/v1/me/passkeys/{id}"), &json!({ "name": "x" }))
        .await
        .expect(404);
    bob.delete(&format!("/v1/me/passkeys/{id}"))
        .await
        .expect(404);
    // The password remains, so the passkey may go.
    c.delete(&format!("/v1/me/passkeys/{id}")).await.expect(204);
    assert!(
        c.get("/v1/me/passkeys").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    c.delete(&format!("/v1/me/passkeys/{id}")).await.expect(404);
}

#[tokio::test]
async fn registration_challenges_are_single_use_and_credential_ids_unique() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    let a = Authn::new();
    // A challenge answered twice.
    let o = alice
        .post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .json();
    let (cdj, att) = a.register(&host(&srv), &origin(&srv), &dec(&o, "challenge"));
    let body = json!({
        "id": B64.encode(&a.id),
        "client_data_json": B64.encode(cdj),
        "attestation_object": B64.encode(att),
    });
    alice.post_json("/v1/me/passkeys", &body).await.expect(201);
    alice.post_json("/v1/me/passkeys", &body).await.expect(401);
    // The same credential id registered again, by anyone, is a conflict.
    let r = register(&srv, &alice, &a, "again").await;
    assert_eq!(r.status, 409, "{}", text(&r));
    let bob = srv.client("bob").await;
    assert_eq!(register(&srv, &bob, &a, "stolen").await.status, 409);
    // No pending registration at all.
    alice.post_json("/v1/me/passkeys", &body).await.expect(401);
    // A registration for another origin is refused.
    let o = alice
        .post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .json();
    let b = Authn::new();
    let (cdj, att) = b.register(
        &host(&srv),
        "https://evil.example.org",
        &dec(&o, "challenge"),
    );
    let r = alice
        .post_json(
            "/v1/me/passkeys",
            &json!({ "id": B64.encode(&b.id), "client_data_json": B64.encode(cdj), "attestation_object": B64.encode(att) }),
        )
        .await;
    assert_eq!(r.status, 401, "{}", text(&r));
}

#[tokio::test]
async fn the_last_way_to_sign_in_cannot_be_deleted() {
    let srv = start().await;
    // Bob has no password: his passkey is his only method.
    let bob = srv.client("bob").await;
    let a = Authn::new();
    let r = register(&srv, &bob, &a, "only").await.expect(201).json();
    let id = r["id"].as_str().unwrap().to_owned();
    let r = bob.delete(&format!("/v1/me/passkeys/{id}")).await;
    assert_eq!(r.status, 409, "{}", text(&r));
    // With a second passkey the first may go.
    let b = Authn::new();
    register(&srv, &bob, &b, "second").await.expect(201);
    bob.delete(&format!("/v1/me/passkeys/{id}"))
        .await
        .expect(204);
    let id2 = B64.encode(&b.id);
    assert_eq!(
        bob.delete(&format!("/v1/me/passkeys/{id2}")).await.status,
        409
    );
}

#[tokio::test]
async fn discovery_offers_passkeys_on_a_secure_context_only() {
    let srv = start().await;
    let d = srv
        .stranger()
        .get("/.well-known/parla")
        .await
        .expect(200)
        .json();
    assert!(
        d["auth"]["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "passkey")
    );
}

// ---- browser sign-in

struct Tab {
    http: reqwest::Client,
    srv_base: String,
    b: Browser,
    csrf: String,
    req: AuthReq,
}

impl Tab {
    async fn open(srv: &TestServer) -> Self {
        let mut b = Browser::new(srv);
        let req = auth_req();
        let p = b.get(&authorize_path(&req)).await;
        assert_eq!(p.status, 200);
        let csrf = p.csrf();
        Self {
            http: reqwest::Client::new(),
            srv_base: srv.base.clone(),
            b,
            csrf,
            req,
        }
    }

    async fn jpost(&mut self, path: &str, body: &Value) -> (u16, Value) {
        let mut rb = self
            .http
            .post(format!("{}{path}", self.srv_base))
            .header("x-csrf-token", &self.csrf)
            .json(body);
        if let Some(c) = &self.b.cookie {
            rb = rb.header("cookie", format!("parla_sid={c}"));
        }
        let r = rb.send().await.unwrap();
        let status = r.status().as_u16();
        for v in r.headers().get_all("set-cookie") {
            if let Some(rest) = v.to_str().unwrap().strip_prefix("parla_sid=") {
                self.b.cookie = Some(rest.split(';').next().unwrap().to_owned());
            }
        }
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn options(&mut self) -> (u16, Value) {
        self.jpost("/webauthn/options", &json!({})).await
    }

    fn body(parts: &(Vec<u8>, Vec<u8>, Vec<u8>), a: &Authn) -> Value {
        json!({
            "id": B64.encode(&a.id),
            "client_data_json": B64.encode(&parts.0),
            "authenticator_data": B64.encode(&parts.1),
            "signature": B64.encode(&parts.2),
            "user_handle": null,
        })
    }

    /// The whole ceremony with `a`.
    async fn passkey(&mut self, srv: &TestServer, a: &mut Authn) -> (u16, Value) {
        let (st, o) = self.options().await;
        assert_eq!(st, 200, "{o}");
        assert_eq!(o["user_verification"], "required");
        let parts = a.assert(&host(srv), &origin(srv), &dec(&o, "challenge"));
        self.jpost("/webauthn/assert", &Self::body(&parts, a)).await
    }

    /// From the redirect to the authorisation code.
    async fn finish(&mut self, redirect: &str) -> String {
        let p = self.b.follow(redirect).await;
        assert_eq!(p.status, 200, "{}", p.body);
        let p = self
            .b
            .post(
                "/oauth/continue",
                &[("csrf", &p.csrf()), ("action", "allow")],
            )
            .await;
        assert_eq!(p.status, 303, "{}", p.body);
        let loc = p.location();
        assert!(loc.starts_with(&self.req.redirect), "{loc}");
        query_of(&loc)["code"].clone()
    }
}

async fn alice_with_passkey(srv: &TestServer) -> Authn {
    give_password(srv, "alice", GOOD_PASSWORD);
    let s = sign_in(srv, "alice", GOOD_PASSWORD).await;
    let a = Authn::new();
    register(srv, &s.raw(srv), &a, "k").await.expect(201);
    a
}

#[tokio::test]
async fn a_passkey_signs_in_and_yields_an_authorisation_code() {
    let srv = start().await;
    let mut a = alice_with_passkey(&srv).await;
    let mut t = Tab::open(&srv).await;
    let (st, j) = t.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    let code = t.finish(j["redirect"].as_str().unwrap()).await;
    let tok = Signed::from(&exchange(&srv, &code, &t.req.pkce.verifier, &t.req.redirect).await);
    assert_eq!(tok.user_id, user_id(&srv, "alice"));
    // The counter moved on: the stored one is now 1.
    let s = srv.storage();
    let row = server_http::store::sql(&*s)
        .passkey(&B64.encode(&a.id))
        .unwrap()
        .unwrap();
    assert_eq!(row.sign_count, 1);
    assert!(row.last_used.is_some());
}

#[tokio::test]
async fn a_passkey_sign_in_is_recorded_when_it_passes_and_when_it_fails() {
    use crate::sign_in_records::{id_of, one, records};
    use parla_server_ext::{Actor, Outcome};

    let srv = start().await;
    let mut a = alice_with_passkey(&srv).await;
    let alice = user_id(&srv, "alice");
    let before = records(&srv, "sign_in.completed").len();

    // A credential nobody registered, then alice's own with a stale counter.
    let mut stranger = Authn::new();
    let st = Tab::open(&srv).await.passkey(&srv, &mut stranger).await.0;
    assert_eq!(st, 401);
    let r = one(&srv, "sign_in.failed");
    assert_eq!(r.actor, Actor::System);
    assert_eq!((&*r.target.kind, &*r.target.id), ("account", "unknown"));
    assert_eq!(r.outcome, Outcome::Denied);
    assert_eq!(id_of(&r, "method"), "passkey");
    assert_eq!(id_of(&r, "reason"), "unknown_credential");
    assert!(r.source_ip.is_some());

    let mut clone = Authn {
        key: a.key.clone(),
        id: a.id.clone(),
        count: 0,
        uv: true,
    };
    let (st, j) = Tab::open(&srv).await.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    let ok = records(&srv, "sign_in.completed");
    assert_eq!(ok.len(), before + 1, "{ok:?}");
    let ok = ok.last().unwrap();
    assert_eq!(ok.actor, Actor::User(alice.clone()));
    assert_eq!(ok.target.id, alice);
    assert_eq!(id_of(ok, "method"), "passkey");
    assert!(ok.source_ip.is_some());

    let st = Tab::open(&srv).await.passkey(&srv, &mut clone).await.0;
    assert_eq!(st, 401);
    let failed = records(&srv, "sign_in.failed");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert_eq!(failed[1].target.id, alice);
    assert_eq!(id_of(&failed[1], "reason"), "rejected");
}

#[tokio::test]
async fn replays_and_cloned_authenticators_are_refused() {
    let srv = start().await;
    let mut a = alice_with_passkey(&srv).await;
    // The same answer sent twice: the challenge is spent by the first.
    let mut t = Tab::open(&srv).await;
    let (_, o) = t.options().await;
    let parts = a.assert(&host(&srv), &origin(&srv), &dec(&o, "challenge"));
    let body = Tab::body(&parts, &a);
    let mut t2 = Tab::open(&srv).await;
    // Answered in another browser session: bound to the session that asked.
    t2.options().await;
    assert_eq!(t2.jpost("/webauthn/assert", &body).await.0, 401);
    assert_eq!(t.jpost("/webauthn/assert", &body).await.0, 200);
    assert_eq!(t.jpost("/webauthn/assert", &body).await.0, 401);
    // A clone that restarts its counter is refused.
    let mut clone = Authn {
        key: a.key.clone(),
        id: a.id.clone(),
        count: 0,
        uv: true,
    };
    let mut t3 = Tab::open(&srv).await;
    let (st, _) = t3.passkey(&srv, &mut clone).await;
    assert_eq!(st, 401);
    // The original, still ahead, signs in.
    let mut t4 = Tab::open(&srv).await;
    assert_eq!(t4.passkey(&srv, &mut a).await.0, 200);
    // An unknown credential, and a missing CSRF header.
    let mut t5 = Tab::open(&srv).await;
    let mut stranger = Authn::new();
    assert_eq!(t5.passkey(&srv, &mut stranger).await.0, 401);
    let mut t6 = Tab::open(&srv).await;
    t6.csrf = "wrong".into();
    assert_eq!(t6.options().await.0, 401);
}

#[tokio::test]
async fn a_passkey_with_user_verification_satisfies_the_second_factor() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(&srv);
    let mut a = Authn::new();
    register(&srv, &c, &a, "k").await.expect(201);
    // Turn on a second factor.
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(200)
        .json();
    let secret = base32_decode(r["secret"].as_str().unwrap()).unwrap();
    let step = step_of(clk.now_us() / SEC);
    c.post_json(
        "/v1/me/totp/confirm",
        &json!({ "code": code_at(&secret, step) }),
    )
    .await
    .expect(200);

    // Password first, then the passkey instead of a code.
    let mut t = Tab::open(&srv).await;
    let p =
        t.b.post(
            "/signin",
            &[
                ("csrf", &t.csrf),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 200);
    assert!(p.body.contains("name=\"code\""));
    assert!(
        p.body.contains("passkey-signin"),
        "the page offers the passkey"
    );
    t.csrf = p.csrf();
    let (st, j) = t.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    t.finish(j["redirect"].as_str().unwrap()).await;

    // Another user's passkey cannot finish alice's half-signed-in session.
    let bob = srv.client("bob").await;
    let mut other = Authn::new();
    register(&srv, &bob, &other, "bobs").await.expect(201);
    let mut t = Tab::open(&srv).await;
    let p =
        t.b.post(
            "/signin",
            &[
                ("csrf", &t.csrf),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    t.csrf = p.csrf();
    assert_eq!(t.passkey(&srv, &mut other).await.0, 401);
}

#[tokio::test]
async fn one_script_file_and_a_policy_that_allows_only_it() {
    let srv = start().await;
    let anon = srv.stranger();
    let js = anon.get("/static/passkey.js").await;
    js.expect(200);
    assert!(
        js.headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert!(text(&js).contains("navigator.credentials"));
    assert!(!text(&js).contains("eval("));
    // The sign-in page carries it, with a policy for that script alone.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let csp = p.header("content-security-policy");
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(csp.contains("connect-src 'self'"), "{csp}");
    assert!(
        !csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"),
        "{csp}"
    );
    assert_eq!(p.body.matches("<script").count(), 1);
    assert!(
        p.body
            .contains("<script src=\"/static/passkey.js\"></script>")
    );
    // Other pages stay script-free with no script policy.
    let p = b.get("/signup").await;
    assert!(!p.body.contains("<script"));
    assert!(!p.header("content-security-policy").contains("script-src"));
}

// ---- the management page

/// Opens the one-use link of `c` in a fresh browser and returns the tab on
/// the management page and its HTML.
async fn manage(srv: &TestServer, c: &common::http::Client) -> (Tab, Page) {
    let l = c
        .post_json("/v1/me/passkeys/link", &json!({}))
        .await
        .expect(200)
        .json();
    let url = l["url"].as_str().unwrap();
    let path = url.strip_prefix(&srv.base).unwrap();
    let mut b = Browser::new(srv);
    let p = b.get(path).await;
    assert_eq!(p.status, 303, "{}", p.body);
    assert_eq!(p.location(), "/security/passkeys");
    // The link is spent.
    assert_eq!(Browser::new(srv).get(path).await.status, 403);
    let page = b.get("/security/passkeys").await;
    assert_eq!(page.status, 200, "{}", page.body);
    let csrf = page.csrf();
    (
        Tab {
            http: reqwest::Client::new(),
            srv_base: srv.base.clone(),
            b,
            csrf,
            req: auth_req(),
        },
        page,
    )
}

#[tokio::test]
async fn the_management_page_registers_renames_and_removes() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let c = sign_in(&srv, "alice", GOOD_PASSWORD).await.raw(&srv);
    let (mut t, page) = manage(&srv, &c).await;
    assert!(page.body.contains("No passkeys yet"));
    assert!(
        page.header("content-security-policy")
            .contains("script-src 'self'")
    );
    assert!(page.body.contains("id=\"passkey-add\""));
    // Without the session, the page is closed.
    assert_eq!(
        Browser::new(&srv).get("/security/passkeys").await.status,
        403
    );
    // Register through the page's endpoints (what the script calls).
    let a = Authn::new();
    let (st, o) = t.jpost("/webauthn/register/options", &json!({})).await;
    assert_eq!(st, 200, "{o}");
    let (cdj, att) = a.register(
        &host(&srv),
        &origin(&srv),
        &dec(&o["public_key"], "challenge"),
    );
    let (st, j) = t
        .jpost(
            "/webauthn/register",
            &json!({ "id": B64.encode(&a.id), "client_data_json": B64.encode(cdj),
                     "attestation_object": B64.encode(att), "name": "Phone" }),
        )
        .await;
    assert_eq!(st, 201, "{j}");
    // The bearer API sees it too.
    let list = c.get("/v1/me/passkeys").await.json();
    assert_eq!(list["items"][0]["name"], "Phone");
    let page = t.b.get("/security/passkeys").await;
    assert!(page.body.contains("Phone"));
    // Removing reads as destructive, renaming does not.
    let remove = page.body.split("/security/passkeys/delete").nth(1).unwrap();
    assert!(remove.contains("class=\"danger small\""), "{remove}");
    let id = B64.encode(&a.id);
    // Rename and remove with plain forms.
    let p =
        t.b.post(
            "/security/passkeys/rename",
            &[("csrf", &t.csrf), ("id", &id), ("name", "Tablet")],
        )
        .await;
    assert_eq!(p.status, 303);
    assert_eq!(
        c.get("/v1/me/passkeys").await.json()["items"][0]["name"],
        "Tablet"
    );
    let p =
        t.b.post(
            "/security/passkeys/delete",
            &[("csrf", "wrong"), ("id", &id)],
        )
        .await;
    assert_eq!(p.status, 403);
    let p =
        t.b.post(
            "/security/passkeys/delete",
            &[("csrf", &t.csrf), ("id", &id)],
        )
        .await;
    assert_eq!(p.status, 303);
    assert!(
        c.get("/v1/me/passkeys").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_management_page_will_not_remove_the_last_way_in() {
    let srv = start().await;
    let bob = srv.client("bob").await;
    let a = Authn::new();
    let id = register(&srv, &bob, &a, "only").await.expect(201).json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (mut t, _) = manage(&srv, &bob).await;
    let p =
        t.b.post(
            "/security/passkeys/delete",
            &[("csrf", &t.csrf), ("id", &id)],
        )
        .await;
    assert_eq!(p.status, 409);
    assert!(p.body.contains("only way to sign in"));
    assert_eq!(
        bob.get("/v1/me/passkeys").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// An account whose only way in is a passkey, marked for a forced password
/// reset: the passkey sign-in leads to the reset form, where the person
/// chooses a first password (which ends the forced reset), and the passkey
/// still signs in afterwards. They are never locked out.
#[tokio::test]
async fn a_forced_reset_of_a_passkey_only_account_is_completed_by_setting_a_password() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let s = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let mut a = Authn::new();
    register(&srv, &s.raw(&srv), &a, "k").await.expect(201);
    let bob = user_id(&srv, "bob");
    // Passkey only: no password is set.
    server_http::store::sql(&*srv.storage())
        .delete_credentials(&bob, "password")
        .unwrap();
    let admin = srv.client("alice").await;
    admin
        .post_json(
            &admin.wpath(&format!("/admin/members/{bob}/force-password-reset")),
            &json!({}),
        )
        .await
        .expect(204);
    let mut t = Tab::open(&srv).await;
    let (st, j) = t.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    let redirect = j["redirect"].as_str().unwrap().to_owned();
    assert!(
        redirect.contains("/reset/"),
        "the reset comes first: {redirect}"
    );
    let form = t.b.follow(&redirect).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let done =
        t.b.post(
            &redirect,
            &[
                ("csrf", &form.csrf()),
                ("password", "a brand new passphrase 42"),
            ],
        )
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    // The flag is gone: the passkey now leads to the consent page.
    let mut t2 = Tab::open(&srv).await;
    let (st, j) = t2.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    assert!(!j["redirect"].as_str().unwrap().contains("/reset/"), "{j}");
    t2.finish(j["redirect"].as_str().unwrap()).await;
    // And the new password works too, followed by the second step the passkey
    // makes necessary.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "bob"),
                ("password", "a brand new passphrase 42"),
            ],
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    assert!(p.body.contains("name=\"code\""));
}

#[tokio::test]
async fn passkey_registration_and_the_management_link_need_a_recent_sign_in_or_password() {
    use common::auth::{GOOD_PASSWORD, give_password, sign_in, start_clocked};
    let clk = common::auth::clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let c = sign_in(&srv, "alice", GOOD_PASSWORD).await.raw(&srv);
    // Right after signing in the link is minted, for two minutes.
    let l = c.post_json("/v1/me/passkeys/link", &json!({})).await;
    l.expect(200);
    assert!(l.json()["expires_in_s"].as_u64().unwrap() <= 120);
    // Eleven minutes on, the token alone is not enough.
    srv.advance(&clk, 11 * 60);
    c.post_json("/v1/me/passkeys/link", &json!({}))
        .await
        .expect(403);
    c.post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .expect(403);
    c.post_json("/v1/me/reauth", &json!({ "password": "not the password" }))
        .await
        .expect(403);
    c.post_json("/v1/me/reauth", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(204);
    c.post_json("/v1/me/passkeys/link", &json!({}))
        .await
        .expect(200);
    c.post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .expect(200);
}

struct UvAuthn {
    key: SigningKey,
    id: Vec<u8>,
    count: u32,
}

impl UvAuthn {
    fn new() -> Self {
        let mut k = [0u8; 32];
        getrandom::fill(&mut k).unwrap();
        let mut id = vec![0u8; 16];
        getrandom::fill(&mut id).unwrap();
        Self {
            key: SigningKey::from_slice(&k).unwrap(),
            id,
            count: 0,
        }
    }

    fn cose(&self) -> Vec<u8> {
        let p = self.key.verifying_key().to_sec1_point(false);
        let mut v = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        v.extend_from_slice(p.x().unwrap());
        v.extend_from_slice(&[0x22, 0x58, 0x20]);
        v.extend_from_slice(p.y().unwrap());
        v
    }

    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        json!({ "type": kind, "challenge": B64.encode(challenge), "origin": origin, "crossOrigin": false })
            .to_string()
            .into_bytes()
    }

    fn register(&self, rp_id: &str, origin: &str, challenge: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(0x01 | 0x40 | 0x04);
        ad.extend_from_slice(&self.count.to_be_bytes());
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        ad.extend_from_slice(&self.id);
        ad.extend_from_slice(&self.cose());
        let mut obj = vec![0xa3, 0x63];
        obj.extend_from_slice(b"fmt");
        obj.push(0x64);
        obj.extend_from_slice(b"none");
        obj.push(0x67);
        obj.extend_from_slice(b"attStmt");
        obj.push(0xa0);
        obj.push(0x68);
        obj.extend_from_slice(b"authData");
        let mut cb = vec![0x59];
        cb.extend_from_slice(&(ad.len() as u16).to_be_bytes());
        cb.extend_from_slice(&ad);
        obj.extend_from_slice(&cb);
        (Self::client_data("webauthn.create", challenge, origin), obj)
    }
}

async fn register_passkey(srv: &TestServer, c: &Client, a: &UvAuthn) {
    let o = c
        .post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .expect(200)
        .json();
    let (cdj, att) = a.register(&host(srv), &srv.base, &dec(&o, "challenge"));
    c.post_json(
        "/v1/me/passkeys",
        &json!({ "id": B64.encode(&a.id), "client_data_json": B64.encode(cdj),
                 "attestation_object": B64.encode(att), "name": "k" }),
    )
    .await
    .expect(201);
}

fn code_of(body: &str) -> String {
    body.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_passkey_only_account_must_pass_a_second_step_after_its_password() {
    let srv = start().await;
    give_password(&srv, "bob", PW);
    let s = sign_in(&srv, "bob", PW).await;
    register_passkey(&srv, &s.raw(&srv), &UvAuthn::new()).await;
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", "bob"), ("password", PW)],
        )
        .await;
    assert_eq!(p.status, 200, "a second step is required: {}", p.body);
    assert!(p.body.contains("name=\"code\""));
}

#[tokio::test]
async fn a_passkey_only_account_must_pass_a_second_step_after_an_emailed_code() {
    let srv = start().await;
    let mailer = srv.mailer();
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
        .await
        .expect(200);
    give_password(&srv, "bob", PW);
    let s = sign_in(&srv, "bob", PW).await;
    register_passkey(&srv, &s.raw(&srv), &UvAuthn::new()).await;
    mailer.take();
    let mut b = Browser::new(&srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    b.post(
        "/signin/email",
        &[("csrf", &csrf), ("email", "bob@example.org")],
    )
    .await;
    let sent = mailer.take();
    assert!(!sent.is_empty(), "no mail was sent");
    let code = code_of(&sent[0].body);
    let ok = b
        .post(
            "/signin/email",
            &[
                ("csrf", &csrf),
                ("email", "bob@example.org"),
                ("code", &code),
            ],
        )
        .await;
    assert_eq!(ok.status, 200, "a second step is required: {}", ok.body);
    assert!(ok.body.contains("name=\"code\""));
}

#[tokio::test]
async fn adding_and_removing_a_passkey_is_recorded() {
    use crate::account_records::{done_by, nothing_typed, proxied};
    use crate::sign_in_records::{CLIENT, behind_proxy, records};

    let srv = start_with(behind_proxy).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = proxied(s.raw(&srv));
    let who = &*s.user_id;
    let (a, b) = (Authn::new(), Authn::new());
    register(&srv, &c, &a, "Typed name").await.expect(201);
    c.delete(&format!("/v1/me/passkeys/{}", B64.encode(&a.id)))
        .await
        .expect(204);
    register(&srv, &c, &b, "Typed name").await.expect(201);
    // The page in the browser has no device of its own.
    let (mut t, _) = manage(&srv, &c).await;
    t.b.with_headers(&[("x-forwarded-for", CLIENT)]);
    let id = B64.encode(&b.id);
    for _ in 0..2 {
        t.b.post(
            "/security/passkeys/delete",
            &[("csrf", &t.csrf), ("id", &id)],
        )
        .await;
    }
    let device = Some(&*s.device_id);
    let added = records(&srv, "passkey.added");
    let removed = records(&srv, "passkey.removed");
    assert_eq!(
        (added.len(), removed.len()),
        (2, 2),
        "{added:?} {removed:?}"
    );
    for (r, device) in [
        (&added[0], device),
        (&added[1], device),
        (&removed[0], device),
        (&removed[1], None),
    ] {
        done_by(r, who, ("account", who), device);
    }
    nothing_typed(&srv, &["Typed", &id, &B64.encode(&a.id)]);
}

#[tokio::test]
async fn a_passkey_that_needs_a_new_password_first_is_recorded() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let s = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let mut a = Authn::new();
    register(&srv, &s.raw(&srv), &a, "k").await.expect(201);
    let admin = srv.client("alice").await;
    let path = format!("/admin/members/{}/force-password-reset", s.user_id);
    admin
        .post_json(&admin.wpath(&path), &json!({}))
        .await
        .expect(204);
    let (st, j) = Tab::open(&srv).await.passkey(&srv, &mut a).await;
    assert_eq!(st, 200, "{j}");
    assert!(j["redirect"].as_str().unwrap().contains("/reset/"), "{j}");
    crate::account_records::stopped_for_a_reset(&srv, &s.user_id, "passkey");
}
