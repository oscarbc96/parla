//! Federated agent identities (research spike): an outside agent trades a
//! signed JWT from an allowed issuer for a short-lived bot token.

use test_support as common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::auth::{clock, start_clocked};
use common::auto::*;
use common::http::{Client, TestServer};
use common::waits::next_frame;
use ring::rand::SystemRandom;
use ring::signature::{self, KeyPair as _};
use serde_json::{Value, json};
use server_http::store::ManualClock;

const GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
/// The least a talking agent needs (see the report).
const SCOPES: [&str; 4] = ["history_read", "channels_manage", "chat_write", "commands"];

// ---------------------------------------------------------------- keys

enum Signer {
    Es(signature::EcdsaKeyPair),
    Rs(signature::RsaKeyPair),
}

impl Signer {
    fn es() -> Self {
        let rng = SystemRandom::new();
        let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let doc = signature::EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Self::Es(signature::EcdsaKeyPair::from_pkcs8(alg, doc.as_ref(), &rng).unwrap())
    }

    /// An RSA key made at test time by `openssl`.
    fn rs() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("k.der");
        let ok = std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .args(["-outform", "DER", "-out"])
            .arg(&out)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "openssl genpkey failed");
        let der = std::fs::read(&out).unwrap();
        Self::Rs(
            signature::RsaKeyPair::from_pkcs8(&der)
                .or_else(|_| signature::RsaKeyPair::from_der(&der))
                .unwrap(),
        )
    }

    fn alg(&self) -> &'static str {
        match self {
            Self::Es(_) => "ES256",
            Self::Rs(_) => "RS256",
        }
    }

    fn jwk(&self, kid: &str) -> Value {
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

    fn jwt(&self, header: &Value, claims: &Value) -> String {
        let input = format!("{}.{}", part(header), part(claims));
        format!("{input}.{}", B64.encode(self.sign(input.as_bytes())))
    }
}

fn part(v: &Value) -> String {
    B64.encode(serde_json::to_vec(v).unwrap())
}

/// The same ES256 signature with `s` replaced by `n - s`: also valid.
fn malleate(token: &str) -> String {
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

// ---------------------------------------------------------------- fake issuer

struct Issuer {
    rx: Receiver,
    key: Signer,
    url: String,
}

/// An issuer with `key` at the root; `/liar` serves a discovery document that
/// names somebody else.
async fn issuer_with(key: Signer) -> Issuer {
    let jwks = Arc::new(Mutex::new(json!({ "keys": [key.jwk("k1")] })));
    let rx = start_receiver(move |hit| {
        let host = hit.header("host").unwrap_or_default();
        let me = format!("http://{host}");
        match hit.path.as_str() {
            "/.well-known/openid-configuration" => Answer::json(&json!({
                "issuer": me, "jwks_uri": format!("{me}/jwks") })),
            "/liar/.well-known/openid-configuration" => Answer::json(&json!({
                "issuer": me, "jwks_uri": format!("{me}/jwks") })),
            "/jwks" => Answer::json(&jwks.lock().unwrap()),
            _ => Answer::status(404),
        }
    })
    .await;
    let url = format!("http://127.0.0.1:{}", rx.port);
    Issuer { rx, key, url }
}

async fn issuer() -> Issuer {
    issuer_with(Signer::es()).await
}

struct Env {
    srv: TestServer,
    clock: Arc<ManualClock>,
    iss: Issuer,
    a: Client,
}

async fn env_with(iss: Issuer) -> Env {
    let clock = clock();
    let allow = allow_receiver(&iss.rx);
    let srv = start_clocked(clock.clone(), move |c| {
        allow(c);
        c.auth.throttle.free_address = 1000;
    })
    .await;
    let a = srv.client("alice").await;
    Env { srv, clock, iss, a }
}

async fn env() -> Env {
    env_with(issuer().await).await
}

impl Env {
    fn now_s(&self) -> u64 {
        self.srv.state.clock.now_us() / 1_000_000
    }

    /// Valid claims for `sub`, with a fresh `jti`.
    fn claims(&self, sub: &str) -> Value {
        let now = self.now_s();
        json!({ "iss": self.iss.url, "sub": sub, "aud": self.srv.base,
            "iat": now, "exp": now + 300, "jti": uuid::Uuid::new_v4().to_string() })
    }

    fn header(&self) -> Value {
        json!({ "alg": self.iss.key.alg(), "kid": "k1", "typ": "JWT" })
    }

    fn token(&self, sub: &str) -> String {
        self.iss.key.jwt(&self.header(), &self.claims(sub))
    }

    fn rule(&self, sponsor: &str) -> Value {
        json!({ "id": "r1", "issuer": self.iss.url, "claims": { "sub": "agent-1" },
            "handle": "deployagent", "display_name": "Deploy agent",
            "sponsor": sponsor, "scopes": SCOPES, "ttl_s": 900 })
    }

    async fn configure(&self, mode: &str, rules: Value) {
        self.put(&json!({ "mode": mode, "issuers": [self.iss.url], "rules": rules }))
            .await;
    }

    async fn put(&self, body: &Value) {
        self.a
            .send(
                reqwest::Method::PUT,
                &self.a.wpath("/agent-access"),
                Some(serde_json::to_vec(body).unwrap()),
            )
            .await
            .expect(200);
    }

    async fn exchange(&self, assertion: &str) -> (u16, Value) {
        let r = reqwest::Client::new()
            .post(format!("{}/oauth/token", self.srv.base))
            .form(&[
                ("grant_type", GRANT),
                ("assertion", assertion),
                ("workspace", &self.a.ws),
            ])
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn agent(&self) -> Client {
        let (s, v) = self.exchange(&self.token("agent-1")).await;
        assert_eq!(s, 200, "{v}");
        let mut c = Client::raw(&self.srv.base, v["access_token"].as_str().unwrap());
        c.ws = self.a.ws.clone();
        c.user_id = v["user_id"].as_str().unwrap().to_owned();
        c
    }

    async fn requests(&self) -> Vec<Value> {
        self.a.wget("/agent-requests").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

fn question() -> Value {
    json!({ "text": "Ship it?", "content": { "blocks": [
        { "type": "paragraph", "inlines": [{ "type": "text", "text": "Ship it?" }] },
        { "type": "actions", "elements": [
            { "type": "button", "id": "yes", "label": "Yes", "value": "yes" },
            { "type": "button", "id": "no", "label": "No", "value": "no" } ] }
    ] } })
}

async fn dm(agent: &Client, other: &str) -> String {
    let r = agent
        .wpost("/conversations/direct", &json!({ "user_ids": [other] }))
        .await;
    r.expect(200);
    r.json()["id"].as_str().unwrap().to_owned()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn blocked_agent_asks_a_person_and_gets_the_answer() {
    let e = env().await;
    let b = e.srv.client("bob").await;
    e.configure("registered", json!([e.rule(&e.a.user_id)]))
        .await;

    let agent = e.agent().await;
    let mut ev = agent.live().await;
    let c = dm(&agent, &b.user_id).await;
    let posted = agent.post_resp(&c, &question()).await;
    posted.expect(201);
    let ts = posted.json()["ts"].as_u64().unwrap();

    assert_eq!(b.message(&c, ts).await.text.trim_end(), "Ship it?");
    b.wpost(
        &format!("/conversations/{c}/messages/{ts}/actions/yes"),
        &json!({}),
    )
    .await
    .expect(202);
    let i = next_frame(&mut ev, "interaction").await;
    assert_eq!(i["user"], json!(b.user_id));
    assert_eq!(i["action"]["value"], "yes");
    let h = i["response"].as_str().unwrap();
    agent
        .wpost(
            &format!("/responses/{h}"),
            &json!({ "mode": "update", "text": "Shipping." }),
        )
        .await
        .expect(200);
    assert_eq!(b.message(&c, ts).await.text, "Shipping.");

    b.post(&c, "and tag the release").await;
    let frames = quiet_jsons(&mut ev).await;
    assert!(
        frames
            .iter()
            .any(|f| f.to_string().contains("and tag the release")),
        "{frames:?}"
    );

    // One stable bot per rule.
    assert_eq!(e.agent().await.user_id, agent.user_id);
}

#[tokio::test]
async fn bad_tokens_are_rejected() {
    let e = env().await;
    let mut rule = e.rule(&e.a.user_id);
    rule["claims"] = json!({ "sub": "agent-1", "ref": "main" });
    let mut liar = e.rule(&e.a.user_id);
    liar["id"] = json!("r2");
    liar["handle"] = json!("liar");
    liar["issuer"] = json!(format!("{}/liar", e.iss.url));
    e.put(&json!({ "mode": "registered",
        "issuers": [e.iss.url, format!("{}/liar", e.iss.url)], "rules": [rule, liar] }))
        .await;

    let now = e.now_s();
    let base = || {
        let mut c = e.claims("agent-1");
        c["ref"] = json!("main");
        c
    };
    let with = |name: &str, v: Value| {
        let mut c = base();
        c[name] = v;
        e.iss.key.jwt(&e.header(), &c)
    };
    let without = |name: &str| {
        let mut c = base();
        c.as_object_mut().unwrap().remove(name);
        e.iss.key.jwt(&e.header(), &c)
    };
    let headed = |h: Value| e.iss.key.jwt(&h, &base());
    let good = e.iss.key.jwt(&e.header(), &base());

    let none = format!(
        "{}.{}.",
        part(&json!({ "alg": "none", "kid": "k1" })),
        part(&base())
    );
    let hs = {
        let input = format!(
            "{}.{}",
            part(&json!({ "alg": "HS256", "kid": "k1" })),
            part(&base())
        );
        let k = ring::hmac::Key::new(
            ring::hmac::HMAC_SHA256,
            e.iss.key.jwk("k1").to_string().as_bytes(),
        );
        format!(
            "{input}.{}",
            B64.encode(ring::hmac::sign(&k, input.as_bytes()))
        )
    };
    let tampered = {
        let p: Vec<&str> = good.split('.').collect();
        let mut c = base();
        c["sub"] = json!("agent-1");
        c["extra"] = json!(true);
        format!("{}.{}.{}", p[0], part(&c), p[2])
    };
    let cases: Vec<(&str, String)> = vec![
        ("wrong aud", with("aud", json!("https://elsewhere.example"))),
        (
            "discovery names another issuer",
            with("iss", json!(format!("{}/liar", e.iss.url))),
        ),
        ("expired", {
            let mut c = base();
            c["iat"] = json!(now - 600);
            c["exp"] = json!(now - 120);
            e.iss.key.jwt(&e.header(), &c)
        }),
        ("no exp", without("exp")),
        ("no iat", without("iat")),
        ("lifetime over one hour", with("exp", json!(now + 3601))),
        ("not yet valid", with("nbf", json!(now + 120))),
        ("empty sub", with("sub", json!(""))),
        ("long sub", with("sub", json!("x".repeat(256)))),
        ("alg none", none),
        ("HS256 with the public key", hs),
        (
            "header alg is not the key's",
            headed(json!({ "alg": "RS256", "kid": "k1" })),
        ),
        (
            "crit",
            headed(json!({ "alg": "ES256", "kid": "k1", "crit": ["x"], "x": 1 })),
        ),
        ("no kid", headed(json!({ "alg": "ES256" }))),
        (
            "unknown kid",
            headed(json!({ "alg": "ES256", "kid": "k9" })),
        ),
        ("tampered payload", tampered),
        ("over 16 KiB", with("pad", json!("x".repeat(17 * 1024)))),
        ("claim mismatch", with("ref", json!("dev"))),
    ];
    for (name, token) in cases {
        let (s, v) = e.exchange(&token).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (400, Some("invalid_grant")),
            "{name}: {v}"
        );
    }

    let (s, v) = e.exchange(&good).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = e.exchange(&good).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (400, Some("invalid_grant")),
        "replay: {v}"
    );

    // Without a jti the token itself is single use, also with the other
    // valid encoding of its ECDSA signature.
    let t = without("jti");
    assert_eq!(e.exchange(&t).await.0, 200);
    assert_eq!(e.exchange(&t).await.0, 400, "replay without jti");
    assert_eq!(e.exchange(&malleate(&t)).await.0, 400, "malleated replay");
}

#[tokio::test]
async fn rs256_is_accepted_and_checked() {
    let e = env_with(issuer_with(Signer::rs()).await).await;
    e.configure("registered", json!([e.rule(&e.a.user_id)]))
        .await;
    let good = e.token("agent-1");
    let (input, _) = good.rsplit_once('.').unwrap();
    let bad = format!("{input}.{}", B64.encode([7u8; 256]));
    assert_eq!(e.exchange(&bad).await.0, 400);
    assert_eq!(e.exchange(&good).await.0, 200);
}

#[tokio::test]
async fn off_and_unlisted_issuers_cause_no_request() {
    let e = env().await;
    // Never configured: off.
    assert_eq!(e.exchange(&e.token("agent-1")).await.0, 400);
    e.configure("off", json!([e.rule(&e.a.user_id)])).await;
    assert_eq!(e.exchange(&e.token("agent-1")).await.0, 400);
    e.put(&json!({ "mode": "open", "issuers": ["https://other.example"], "rules": [] }))
        .await;
    let (s, v) = e.exchange(&e.token("agent-1")).await;
    assert_eq!((s, v["error"].as_str()), (400, Some("invalid_grant")));
    assert_eq!(e.iss.rx.hits().len(), 0);
}

#[tokio::test]
async fn open_mode_waits_for_an_admin_and_registered_mode_records_nothing() {
    let e = env().await;
    e.configure("registered", json!([])).await;
    let (_, v) = e.exchange(&e.token("agent-1")).await;
    assert_eq!(v["error"], "invalid_grant");
    assert!(e.requests().await.is_empty());

    e.configure("open", json!([])).await;
    for _ in 0..2 {
        let (s, v) = e.exchange(&e.token("agent-1")).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (400, Some("authorization_pending")),
            "{v}"
        );
    }
    let pending = e.requests().await;
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0]["sub"], "agent-1");
    assert_eq!(pending[0]["issuer"], json!(e.iss.url));
    let bots = e.a.wget("/bots").await.expect(200).json();
    assert!(bots["items"].as_array().unwrap().is_empty(), "{bots}");

    let id = pending[0]["id"].as_str().unwrap();
    e.a.wpost(
        &format!("/agent-requests/{id}/approve"),
        &json!({ "handle": "newagent", "display_name": "New agent", "scopes": SCOPES }),
    )
    .await
    .expect(200);
    assert!(e.requests().await.is_empty());
    let (s, v) = e.exchange(&e.token("agent-1")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["expires_in"], 900);
    assert!(v.get("refresh_token").is_none());
    // Exact issuer and subject: another subject stays pending.
    let (_, v) = e.exchange(&e.token("agent-2")).await;
    assert_eq!(v["error"], "authorization_pending");
}

#[tokio::test]
async fn expired_tokens_do_not_fill_the_bots_token_cap() {
    let e = env().await;
    e.configure("registered", json!([e.rule(&e.a.user_id)]))
        .await;
    for i in 0..12 {
        let (s, v) = e.exchange(&e.token("agent-1")).await;
        assert_eq!(s, 200, "exchange {i}: {v}");
        e.clock.advance(1000 * 1_000_000);
    }
}

#[tokio::test]
async fn a_deactivated_sponsor_ends_the_agent() {
    let e = env().await;
    let b = e.srv.client("bob").await;
    e.a.set_perm("create_bots", "members").await;
    e.configure("registered", json!([e.rule(&b.user_id)])).await;
    let agent = e.agent().await;
    agent.get("/v1/session").await.expect(200);
    e.a.patch_member(&b.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    agent.get("/v1/session").await.expect(401);
    let (s, v) = e.exchange(&e.token("agent-1")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (400, Some("invalid_grant")),
        "{v}"
    );
}

#[tokio::test]
async fn admin_routes_refuse_members_and_bots_and_bad_settings() {
    let e = env().await;
    let b = e.srv.client("bob").await;
    e.configure("registered", json!([e.rule(&e.a.user_id)]))
        .await;
    let agent = e.agent().await;
    let (_, bot) = full_bot(&e.srv, &e.a, "other", None).await;
    for c in [&b, &agent, &bot] {
        let p = c.wpath("/agent-access");
        c.get(&p).await.expect(403);
        c.send(reqwest::Method::PUT, &p, Some(b"{}".to_vec()))
            .await
            .expect(403);
        c.get(&c.wpath("/agent-requests")).await.expect(403);
        c.post_json(
            &c.wpath("/agent-requests/x/approve"),
            &json!({ "handle": "x", "display_name": "X", "scopes": ["chat_write"] }),
        )
        .await
        .expect(403);
    }

    let bad = |name: &str, v: Value| {
        let mut r = e.rule(&e.a.user_id);
        r[name] = v;
        r
    };
    let rules = [
        bad("claims", json!({})),
        bad("claims", json!({ "ref": "main" })),
        bad("scopes", json!(["admin"])),
        bad("ttl_s", json!(59)),
        bad("ttl_s", json!(3601)),
        bad("sponsor", json!(agent.user_id)),
        bad("sponsor", json!("u_nobody")),
        bad("issuer", json!("https://unlisted.example")),
    ];
    let p = e.a.wpath("/agent-access");
    for r in rules {
        let body = json!({ "mode": "registered", "issuers": [e.iss.url], "rules": [r] });
        e.a.send(
            reqwest::Method::PUT,
            &p,
            Some(serde_json::to_vec(&body).unwrap()),
        )
        .await
        .expect(400);
    }
    let body = json!({ "mode": "registered", "issuers": ["ftp://x.example"], "rules": [] });
    e.a.send(
        reqwest::Method::PUT,
        &p,
        Some(serde_json::to_vec(&body).unwrap()),
    )
    .await
    .expect(400);
    let got = e.a.get(&p).await.expect(200).json();
    assert_eq!(got["rules"][0]["bot"], json!(agent.user_id));
}

/// Evidence for the report: what the minimal scopes also allow, what a
/// recipient can do about a bot DM, and a click with the agent gone.
#[tokio::test]
async fn what_an_agent_with_the_minimal_scopes_can_and_cannot_do() {
    let e = env().await;
    let b = e.srv.client("bob").await;
    let ops = e.a.create_channel("ops", "channel", &[]).await.id;
    e.a.post(&ops, "secret plans").await;
    e.configure("registered", json!([e.rule(&e.a.user_id)]))
        .await;
    let agent = e.agent().await;

    agent.get(&agent.wpath("/members")).await.expect(403);
    agent
        .get(&agent.wpath("/conversations?filter=joinable"))
        .await
        .expect(403);
    let history = agent.wpath(&format!("/conversations/{ops}/messages"));
    agent.get(&history).await.expect(404);
    agent
        .wpost(&format!("/conversations/{ops}/join"), &json!({}))
        .await
        .expect(200);
    assert!(
        agent
            .get(&history)
            .await
            .expect(200)
            .json()
            .to_string()
            .contains("secret plans")
    );
    agent
        .wpost(
            "/conversations",
            &json!({ "kind": "channel", "name": "agent-made", "member_ids": [b.user_id] }),
        )
        .await
        .expect(201);
    let command = agent
        .wpost(
            "/commands",
            &json!({ "name": "agentcmd", "description": "d" }),
        )
        .await
        .status;
    let auto = agent
        .wpost(
            "/auto-replies",
            &json!({ "phrase": "plans", "reply": "agent says" }),
        )
        .await
        .status;
    eprintln!("register command: {command}, auto reply: {auto}");

    // The recipient can mute or hide the DM, not leave it; a new message
    // reopens it.
    let c = dm(&agent, &b.user_id).await;
    let ts = agent.post_resp(&c, &question()).await.json()["ts"]
        .as_u64()
        .unwrap();
    b.wpost(&format!("/conversations/{c}/leave"), &json!({}))
        .await
        .expect(403);
    let prefs = b.wpath(&format!("/conversations/{c}/prefs"));
    b.send(
        reqwest::Method::PUT,
        &prefs,
        Some(br#"{"is_muted":true,"is_open":false}"#.to_vec()),
    )
    .await
    .expect(200);
    agent.post(&c, "still here").await;
    let conv = b
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .find(|x| x.id == c);
    assert!(conv.is_some(), "a new message reopens the hidden DM");

    // Nobody is listening: the click fails for the person.
    let r = b
        .wpost(
            &format!("/conversations/{c}/messages/{ts}/actions/yes"),
            &json!({}),
        )
        .await;
    r.expect(503);
    let mut ev = agent.live().await;
    assert!(
        common::waits::none_of(&mut ev, "interaction").await,
        "not replayed"
    );
}
