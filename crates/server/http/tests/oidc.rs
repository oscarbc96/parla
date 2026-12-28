//! Verification of tokens signed by an outside OIDC issuer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Value, json};
use server_http::auth::oidc::{IssuerPolicy, Refusal, Verified, unverified_issuer};
use server_http::store::ManualClock;
use test_support::auth::start_clocked;
use test_support::auto::{Answer, allow_receiver};
use test_support::http::TestServer;
use test_support::oidc::{
    Issuer, KID, Signer, issuer, issuer_answering, issuer_with, malleate, now_s, part,
};

struct Env {
    srv: TestServer,
    clock: Arc<ManualClock>,
    iss: Issuer,
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(now_s() * 1_000_000))
}

async fn env_with(iss: Issuer) -> Env {
    env_at(clock(), iss).await
}

async fn env_at(clock: Arc<ManualClock>, iss: Issuer) -> Env {
    let srv = start_clocked(clock.clone(), allow_receiver(&iss.rx)).await;
    Env { srv, clock, iss }
}

async fn env() -> Env {
    env_with(issuer().await).await
}

impl Env {
    fn policy(&self) -> IssuerPolicy {
        IssuerPolicy {
            url: self.iss.url.clone(),
            max_lifetime_s: 3600,
            jwks: None,
        }
    }

    fn claims(&self) -> Value {
        self.iss.claims("agent-1", &self.srv.base)
    }

    /// Valid claims with `name` set to `v`; `Null` removes it.
    fn with(&self, name: &str, v: Value) -> Value {
        let mut c = self.claims();
        if v.is_null() {
            c.as_object_mut().unwrap().remove(name);
        } else {
            c[name] = v;
        }
        c
    }

    /// A good token but for its key id, which the issuer does not publish.
    fn strange(&self, n: u32) -> String {
        let header = self.iss.key.header(&format!("new-{n}"));
        self.iss.key.jwt(&header, &self.claims())
    }

    async fn verify_as(&self, policy: &IssuerPolicy, token: &str) -> Result<Verified, Refusal> {
        let st = &self.srv.state;
        st.oidc.verify(st, policy, &self.srv.base, token).await
    }

    async fn verify(&self, token: &str) -> Result<Verified, Refusal> {
        self.verify_as(&self.policy(), token).await
    }
}

#[tokio::test]
async fn good_tokens_pass() {
    for key in [Signer::es(), Signer::rs()] {
        let alg = key.alg();
        let e = env_with(issuer_with(key).await).await;
        for aud in [
            json!(e.srv.base),
            json!(["https://elsewhere.example", e.srv.base]),
        ] {
            let mut c = e.with("aud", aud.clone());
            c["repository_id"] = json!("456");
            let token = e.iss.token(&c);
            assert_eq!(unverified_issuer(&token), Ok(e.iss.url.clone()));
            let v = e
                .verify(&token)
                .await
                .unwrap_or_else(|r| panic!("{alg} {aud}: {r}"));
            assert_eq!(v.issuer, e.iss.url);
            assert_eq!(v.sub, "agent-1");
            assert_eq!(v.claims["repository_id"], "456");
            // Kept until no server accepts the token: past the leeway.
            assert_eq!(v.expires_s, c["exp"].as_u64().unwrap() + 61);
            let jti = c["jti"].as_str().unwrap();
            assert_eq!(
                v.token_key,
                server_http::auth::tokens::sha256_hex(&format!("{}\n{jti}", e.iss.url))
            );
        }
        // One discovery for both tokens.
        assert_eq!(e.iss.hits("/jwks"), 1);
    }
}

#[tokio::test]
async fn the_leeway_covers_a_minute() {
    let e = env().await;
    let now = now_s();
    let mut c = e.claims();
    c["iat"] = json!(now + 40);
    c["nbf"] = json!(now + 40);
    e.verify(&e.iss.token(&c)).await.expect("a fast issuer");
    c["iat"] = json!(now - 300);
    c["nbf"] = json!(now - 300);
    c["exp"] = json!(now - 40);
    e.verify(&e.iss.token(&c)).await.expect("a slow issuer");
}

#[tokio::test]
async fn bad_tokens_are_refused() {
    let e = env().await;
    let now = now_s();
    let headed = |h: Value| e.iss.key.jwt(&h, &e.claims());
    let signed = |name: &str, v: Value| e.iss.token(&e.with(name, v));

    let none = format!(
        "{}.{}.",
        part(&json!({ "alg": "none", "kid": KID })),
        part(&e.claims())
    );
    let hs = {
        let input = format!(
            "{}.{}",
            part(&json!({ "alg": "HS256", "kid": KID })),
            part(&e.claims())
        );
        let key = e.iss.key.jwk(KID).to_string();
        let mut m = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        m.update(input.as_bytes());
        format!("{input}.{}", B64.encode(m.finalize().into_bytes()))
    };
    let tampered = {
        let good = e.iss.token(&e.claims());
        let p: Vec<&str> = good.split('.').collect();
        format!("{}.{}.{}", p[0], part(&e.with("sub", json!("root"))), p[2])
    };
    let expired = {
        let mut c = e.with("iat", json!(now - 600));
        c["exp"] = json!(now - 120);
        e.iss.token(&c)
    };
    let mut twice = headed(json!({ "alg": "ES256", "kid": KID }));
    twice.push_str(".AAAA");

    let cases: Vec<(&str, String, Refusal)> = vec![
        ("expired", expired, "expired"),
        ("no exp", signed("exp", Value::Null), "claim missing"),
        ("text exp", signed("exp", json!("soon")), "claim missing"),
        (
            "future iat",
            signed("iat", json!(now + 120)),
            "not yet valid",
        ),
        ("no iat", signed("iat", Value::Null), "iat"),
        ("text iat", signed("iat", json!("now")), "iat"),
        ("negative iat", signed("iat", json!(-1)), "iat"),
        (
            "future nbf",
            signed("nbf", json!(now + 120)),
            "not yet valid",
        ),
        ("text nbf", signed("nbf", json!("now")), "claim format"),
        (
            "lifetime above the issuer's",
            signed("exp", json!(now + 3700)),
            "lifetime",
        ),
        (
            "wrong aud",
            signed("aud", json!("https://elsewhere.example")),
            "aud",
        ),
        (
            "wrong aud list",
            signed("aud", json!(["https://elsewhere.example"])),
            "aud",
        ),
        ("empty aud list", signed("aud", json!([])), "aud"),
        ("no aud", signed("aud", Value::Null), "claim missing"),
        ("no sub", signed("sub", Value::Null), "claim missing"),
        ("empty sub", signed("sub", json!("")), "sub"),
        ("long sub", signed("sub", json!("x".repeat(256))), "sub"),
        ("numeric jti", signed("jti", json!(7)), "jti"),
        (
            "another issuer",
            signed("iss", json!("https://elsewhere.example")),
            "issuer",
        ),
        (
            "a list of issuers",
            signed("iss", json!([e.iss.url])),
            "iss",
        ),
        ("alg none", none, "alg"),
        ("HS256 with the public key", hs, "alg"),
        (
            "RS256 header on an EC key",
            headed(json!({ "alg": "RS256", "kid": KID })),
            "alg is not the key's",
        ),
        (
            "crit",
            headed(json!({ "alg": "ES256", "kid": KID, "crit": ["x"], "x": 1 })),
            "crit",
        ),
        (
            "crit the library knows",
            headed(json!({ "alg": "ES256", "kid": KID, "crit": ["b64"], "b64": true })),
            "crit",
        ),
        (
            "null crit",
            headed(json!({ "alg": "ES256", "kid": KID, "crit": null })),
            "crit",
        ),
        ("no kid", headed(json!({ "alg": "ES256" })), "kid"),
        (
            "unknown kid",
            headed(json!({ "alg": "ES256", "kid": "k9" })),
            "unknown kid",
        ),
        ("tampered payload", tampered, "signature"),
        (
            "17 KiB",
            signed("pad", json!("x".repeat(17 * 1024))),
            "too large",
        ),
        ("four parts", twice, "shape"),
        ("not a token", "x".into(), "shape"),
    ];
    for (name, token, why) in cases {
        assert_eq!(e.verify(&token).await.err(), Some(why), "{name}");
    }
    e.verify(&e.iss.token(&e.claims())).await.expect("good");
}

#[tokio::test]
async fn an_unlisted_issuer_causes_no_request() {
    let e = env().await;
    let policy = IssuerPolicy {
        url: "https://listed.example".into(),
        ..e.policy()
    };
    let r = e.verify_as(&policy, &e.iss.token(&e.claims())).await;
    assert_eq!(r.err(), Some("issuer"));
    assert_eq!(e.iss.rx.hits().len(), 0);
}

#[tokio::test]
async fn the_lifetime_limit_is_the_issuers() {
    let e = env().await;
    let token = e.iss.token(&e.claims());
    let policy = |max_lifetime_s| IssuerPolicy {
        max_lifetime_s,
        ..e.policy()
    };
    assert_eq!(
        e.verify_as(&policy(299), &token).await.err(),
        Some("lifetime")
    );
    e.verify_as(&policy(300), &token).await.expect("exactly");
}

#[tokio::test]
async fn a_malleated_signature_has_the_same_token_key() {
    let e = env().await;
    let token = e.iss.token(&e.with("jti", Value::Null));
    let other = malleate(&token);
    assert_ne!(token, other);
    let a = e.verify(&token).await.expect("the token");
    let b = e.verify(&other).await.expect("its second form");
    assert_eq!(a.token_key, b.token_key);

    let next = e.iss.token(&e.with("exp", json!(now_s() + 200)));
    assert_ne!(e.verify(&next).await.unwrap().token_key, a.token_key);
}

#[tokio::test]
async fn uploaded_keys_cause_no_request() {
    let e = env().await;
    let token = e.iss.token(&e.claims());
    let with_keys = |jwks: Value| IssuerPolicy {
        jwks: Some(jwks),
        ..e.policy()
    };
    let jwk = e.iss.key.jwk(KID);
    e.verify_as(&with_keys(json!({ "keys": [jwk] })), &token)
        .await
        .expect("an uploaded key");

    let edited = |name: &str, v: Value| {
        let mut k = jwk.clone();
        k[name] = v;
        k
    };
    let short = json!({ "kty": "RSA", "kid": KID, "e": "AQAB", "n": B64.encode([0xff; 255]) });
    // Leading zeros do not make a short key long.
    let mut n = vec![0; 8];
    n.extend([0xff; 255]);
    let padded = json!({ "kty": "RSA", "kid": KID, "e": "AQAB", "n": B64.encode(n) });
    let rs = e
        .iss
        .key
        .jwt(&json!({ "alg": "RS256", "kid": KID }), &e.claims());
    for (name, key, token, why) in [
        (
            "encryption key",
            edited("use", json!("enc")),
            &token,
            "key use",
        ),
        (
            "key of another alg",
            edited("alg", json!("ES384")),
            &token,
            "alg is not the key's",
        ),
        (
            "other curve",
            edited("crv", json!("P-384")),
            &token,
            "key type",
        ),
        (
            "symmetric key",
            edited("kty", json!("oct")),
            &token,
            "key type",
        ),
        ("half a point", edited("x", json!("AAAA")), &token, "key"),
        ("short RSA key", short, &rs, "rsa key too small"),
        ("padded RSA key", padded, &rs, "rsa key too small"),
    ] {
        let r = e
            .verify_as(&with_keys(json!({ "keys": [key] })), token)
            .await;
        assert_eq!(r.err(), Some(why), "{name}");
    }
    // The usable one of two keys with the same id.
    let two = json!({ "keys": [edited("use", json!("enc")), jwk] });
    e.verify_as(&with_keys(two), &token)
        .await
        .expect("the signing key");
    let zeros = [vec![0; 1000], vec![0xff; 256]].concat();
    for (name, n, exp) in [
        ("over 8192 bits", vec![0xff; 1025], "AQAB".to_owned()),
        ("long only by its zeros", zeros, "AQAB".to_owned()),
        ("long exponent", vec![0xff; 256], "A".repeat(20)),
    ] {
        let key = json!({ "kty": "RSA", "kid": KID, "e": exp, "n": B64.encode(n) });
        let r = e.verify_as(&with_keys(json!({ "keys": [key] })), &rs).await;
        assert_eq!(r.err(), Some("rsa key too large"), "{name}");
    }
    // The right point, written longer.
    let x = B64.decode(jwk["x"].as_str().unwrap()).unwrap();
    let long = edited("x", json!(B64.encode([vec![0], x].concat())));
    let r = e
        .verify_as(&with_keys(json!({ "keys": [long] })), &token)
        .await;
    assert_eq!(r.err(), Some("key"));
    for (jwks, why) in [(json!({ "keys": [] }), "unknown kid"), (json!([]), "jwks")] {
        let r = e.verify_as(&with_keys(jwks), &token).await;
        assert_eq!(r.err(), Some(why));
    }
    assert_eq!(e.iss.rx.hits().len(), 0);
}

#[tokio::test]
async fn an_unknown_kid_refetches_once_a_minute() {
    let e = env().await;
    e.verify(&e.iss.token(&e.claims())).await.expect("good");
    for n in 0..5 {
        assert_eq!(e.verify(&e.strange(n)).await.err(), Some("unknown kid"));
    }
    let first = e.iss.hits("/jwks");
    assert!(first <= 2, "{first} fetches");
    // The known key still works, without a request.
    e.verify(&e.iss.token(&e.claims())).await.expect("good");
    assert_eq!(e.iss.hits("/jwks"), first);

    e.clock.advance(61 * 1_000_000);
    for n in 5..10 {
        assert_eq!(e.verify(&e.strange(n)).await.err(), Some("unknown kid"));
    }
    assert_eq!(e.iss.hits("/jwks"), first + 1);
}

#[tokio::test]
async fn tokens_that_arrive_together_share_one_fetch() {
    let e = env().await;
    let token = e.iss.token(&e.claims());
    let all = futures::future::join_all((0..8).map(|_| e.verify(&token))).await;
    assert!(all.iter().all(Result::is_ok));
    assert_eq!(e.iss.hits("/jwks"), 1);
}

#[tokio::test]
async fn a_failing_issuer_is_not_asked_for_every_token() {
    let e = env().await;
    let policy = IssuerPolicy {
        url: format!("{}/down", e.iss.url),
        ..e.policy()
    };
    let token = e.iss.token(&e.with("iss", json!(policy.url)));
    for _ in 0..3 {
        assert!(e.verify_as(&policy, &token).await.is_err());
    }
    let asked = || e.iss.hits("/down/.well-known/openid-configuration");
    assert_eq!(asked(), 1);
    e.clock.advance(11 * 1_000_000);
    assert!(e.verify_as(&policy, &token).await.is_err());
    assert_eq!(asked(), 2);
}

#[tokio::test]
async fn a_discovery_document_naming_another_issuer_is_refused() {
    let e = env().await;
    let policy = IssuerPolicy {
        url: format!("{}/liar", e.iss.url),
        ..e.policy()
    };
    let token = e.iss.token(&e.with("iss", json!(policy.url)));
    assert_eq!(
        e.verify_as(&policy, &token).await.err(),
        Some("discovery issuer")
    );
    assert_eq!(e.iss.hits("/jwks"), 0);
}

#[tokio::test]
async fn an_issuer_that_hangs_is_asked_once_by_waiting_tokens() {
    let clock = clock();
    let c = clock.clone();
    // Each answer takes longer than the gap after a failure.
    let hanging = issuer_answering(Signer::es(), Duration::from_millis(100), move |_| {
        c.advance(20 * 1_000_000);
        Some(Answer::status(500))
    });
    let e = env_at(clock, hanging.await).await;
    let token = e.iss.token(&e.claims());
    let all = futures::future::join_all((0..5).map(|_| e.verify(&token))).await;
    assert!(all.iter().all(Result::is_err));
    assert_eq!(e.iss.rx.hits().len(), 1);
}

#[tokio::test]
async fn a_key_at_hand_does_not_wait_for_a_fetch() {
    let slow = issuer_answering(Signer::es(), Duration::from_millis(500), |_| None);
    let e = env_with(slow.await).await;
    let token = e.iss.token(&e.claims());
    e.verify(&token).await.expect("good");
    e.clock.advance(61 * 1_000_000);
    let strange = e.strange(1);
    let known = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        e.verify(&token).await
    };
    tokio::select! {
        r = e.verify(&strange) => panic!("the fetch ended first: {r:?}"),
        r = known => { r.expect("good"); }
    }
}

#[tokio::test]
async fn a_caller_that_goes_away_does_not_undo_the_gap() {
    let slow = issuer_answering(Signer::es(), Duration::from_millis(200), |_| None);
    let e = env_with(slow.await).await;
    for n in 0..3 {
        let gone = tokio::time::timeout(Duration::from_millis(50), e.verify(&e.strange(n))).await;
        assert!(gone.is_err(), "the caller left during the fetch");
    }
    assert_eq!(e.verify(&e.strange(9)).await.err(), Some("unknown kid"));
    assert_eq!(e.iss.hits("/.well-known/openid-configuration"), 1);
    assert_eq!(e.iss.hits("/jwks"), 1);
}

#[tokio::test]
async fn keys_the_issuer_withdrew_stop_working() {
    const SAME: u8 = 0;
    const DOWN: u8 = 1;
    const WITHDRAWN: u8 = 2;
    let mode = Arc::new(AtomicU8::new(SAME));
    let m = mode.clone();
    let iss = issuer_answering(Signer::es(), Duration::ZERO, move |hit| {
        match m.load(Ordering::SeqCst) {
            DOWN => Some(Answer::status(500)),
            WITHDRAWN if hit.path == "/jwks" => {
                Some(Answer::json(&json!({ "keys": [Signer::es().jwk("k2")] })))
            }
            _ => None,
        }
    });
    let e = env_with(iss.await).await;
    let token = e.iss.token(&e.claims());
    e.verify(&token).await.expect("good");

    mode.store(DOWN, Ordering::SeqCst);
    e.clock.advance(599 * 1_000_000);
    e.verify(&token).await.expect("still kept");
    e.clock.advance(2 * 1_000_000);
    assert_eq!(e.verify(&token).await.err(), Some("fetch"));
    assert_eq!(e.verify(&token).await.err(), Some("issuer keys"));

    mode.store(WITHDRAWN, Ordering::SeqCst);
    e.clock.advance(11 * 1_000_000);
    assert_eq!(e.verify(&token).await.err(), Some("unknown kid"));
}

#[tokio::test]
async fn an_http_issuer_is_refused_unless_allowed() {
    let iss = issuer().await;
    let allow = allow_receiver(&iss.rx);
    let clock = clock();
    let srv = start_clocked(clock.clone(), move |c| {
        allow(c);
        c.deliveries.allow_http = false;
    })
    .await;
    let e = Env { srv, clock, iss };
    let r = e.verify(&e.iss.token(&e.claims())).await;
    assert_eq!(r.err(), Some("scheme"));
    assert_eq!(e.iss.rx.hits().len(), 0);
}

#[tokio::test]
async fn a_published_key_set_is_kept_within_limits() {
    let set = |lead: Vec<Value>, kid: &str, key: Signer| {
        let keys = [lead, vec![key.jwk(kid)]].concat();
        issuer_answering(key, Duration::ZERO, move |hit| {
            (hit.path == "/jwks").then(|| Answer::json(&json!({ "keys": keys })))
        })
    };
    let others = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| Signer::es().jwk(&format!("other-{i}")))
            .collect()
    };
    let mut enc = Signer::es().jwk(KID);
    enc["use"] = json!("enc");
    let (fits, long) = ("k".repeat(256), "k".repeat(257));
    for (name, lead, kid, want) in [
        ("an unusable key of the same id", vec![enc], KID, None),
        ("the 32nd key", others(31), KID, None),
        ("the 33rd key", others(32), KID, Some("unknown kid")),
        ("a kid of 256 bytes", vec![], fits.as_str(), None),
        ("a kid of 257", vec![], long.as_str(), Some("unknown kid")),
    ] {
        let e = env_with(set(lead, kid, Signer::es()).await).await;
        let token = e.iss.key.jwt(&e.iss.key.header(kid), &e.claims());
        assert_eq!(e.verify(&token).await.err(), want, "{name}");
    }
}
