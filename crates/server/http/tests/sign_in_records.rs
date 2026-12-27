//! Action records of sign-ins, token exchanges and personal access tokens:
//! one for each success and failure, with the client's address and never the
//! text that was typed. The passkey pair is in `passkeys.rs`.

use test_support as common;

use std::net::IpAddr;
use std::time::Duration;

use common::auth::*;
use common::convs_people::SEC;
use common::http::{Client, TestServer};
use parla_server_ext::{Actor, NewAction, Outcome};
use serde_json::json;
use server_http::auth::totp::{base32_decode, code_at, step_of};
use server_http::config::{Cidr, Config};

pub(crate) const CLIENT: &str = "203.0.113.7";

/// The records called `action`, oldest first.
pub(crate) fn records(srv: &TestServer, action: &str) -> Vec<NewAction> {
    all(srv)
        .into_iter()
        .filter(|a| a.action == action)
        .collect()
}

fn all(srv: &TestServer) -> Vec<NewAction> {
    let page = srv.storage().read_actions(None, 1000).unwrap();
    page.records.into_iter().map(|r| r.action).collect()
}

/// The only record called `action`.
pub(crate) fn one(srv: &TestServer, action: &str) -> NewAction {
    let mut r = records(srv, action);
    assert_eq!(r.len(), 1, "records of {action}: {:?}", all(srv));
    r.remove(0)
}

pub(crate) fn id_of<'a>(a: &'a NewAction, key: &str) -> &'a str {
    a.ids.get(key).map_or("", String::as_str)
}

pub(crate) fn behind_proxy(c: &mut Config) {
    c.trusted_proxies = vec![Cidr::parse("127.0.0.0/8").unwrap()];
}

fn browser(srv: &TestServer, from: &str) -> Browser {
    let mut b = Browser::new(srv);
    b.with_headers(&[("x-forwarded-for", from)]);
    b
}

/// Opens the sign-in page and sends a password; the browser and the answer.
async fn password(srv: &TestServer, from: &str, who: &str, pw: &str) -> (Browser, Page) {
    let mut b = browser(srv, from);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let csrf = p.csrf();
    let fields = [("csrf", &*csrf), ("identifier", who), ("password", pw)];
    let p = b.post("/signin", &fields).await;
    (b, p)
}

#[tokio::test]
async fn a_password_sign_in_is_recorded_with_the_proxied_address() {
    let srv = start_with(behind_proxy).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (_, p) = password(&srv, CLIENT, "alice", GOOD_PASSWORD).await;
    assert_eq!(p.status, 303, "{}", p.body);
    let alice = user_id(&srv, "alice");
    let r = one(&srv, "sign_in.completed");
    assert_eq!(r.actor, Actor::User(alice.clone()));
    assert_eq!(
        (&*r.target.kind, &*r.target.id),
        ("account", alice.as_str())
    );
    assert_eq!(id_of(&r, "method"), "password");
    assert_eq!(r.outcome, Outcome::Ok);
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
    assert!(records(&srv, "sign_in.failed").is_empty());
}

#[tokio::test]
async fn a_forwarded_address_from_an_untrusted_peer_is_not_recorded() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    password(&srv, CLIENT, "alice", GOOD_PASSWORD).await;
    let r = one(&srv, "sign_in.completed");
    assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
}

#[tokio::test]
async fn a_full_ipv6_address_is_recorded() {
    let srv = start_with(behind_proxy).await;
    password(&srv, "2001:db8:1:2:3:4:5:6", "alice", "not the password").await;
    let r = one(&srv, "sign_in.failed");
    assert_eq!(r.source_ip, "2001:db8:1:2:3:4:5:6".parse::<IpAddr>().ok());
}

#[tokio::test]
async fn a_wrong_password_names_a_known_account_and_never_the_typed_text() {
    let srv = start_with(behind_proxy).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (_, known) = password(&srv, CLIENT, "alice", "typed-secret-one").await;
    let (_, unknown) = password(&srv, CLIENT, "typed-name@example.org", "typed-secret-two").await;
    assert_eq!((known.status, unknown.status), (401, 401));

    let failed = records(&srv, "sign_in.failed");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert_eq!(failed[0].target.id, user_id(&srv, "alice"));
    assert_eq!(failed[1].target.id, "unknown");
    for r in &failed {
        assert_eq!(r.actor, Actor::System);
        assert_eq!(r.target.kind, "account");
        assert_eq!(r.outcome, Outcome::Denied);
        assert_eq!(id_of(r, "method"), "password");
        assert_eq!(id_of(r, "reason"), "wrong_credentials");
        assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
    }
    let text = format!("{:?}", all(&srv));
    assert!(!text.contains("typed"), "{text}");
    assert!(records(&srv, "sign_in.completed").is_empty());
}

#[tokio::test]
async fn a_second_factor_is_recorded_when_it_passes_and_when_it_fails() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), behind_proxy).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let c = srv.client("alice").await;
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(200)
        .json();
    let secret = base32_decode(r["secret"].as_str().unwrap()).unwrap();
    let now = |clk: &server_http::store::ManualClock| code_at(&secret, step_of(clk.now_us() / SEC));
    c.post_json("/v1/me/totp/confirm", &json!({ "code": now(&clk) }))
        .await
        .expect(200);
    srv.advance(&clk, 90);
    let right = now(&clk);
    let wrong = if right == "000000" {
        "111111"
    } else {
        "000000"
    };

    let (mut b, p) = password(&srv, CLIENT, "alice", GOOD_PASSWORD).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let first = one(&srv, "sign_in.first_factor_passed");
    assert_eq!(id_of(&first, "method"), "password");
    assert!(records(&srv, "sign_in.completed").is_empty());

    let csrf = p.csrf();
    let bad = b
        .post("/signin/code", &[("csrf", &csrf), ("code", wrong)])
        .await;
    assert_eq!(bad.status, 401, "{}", bad.body);
    let alice = user_id(&srv, "alice");
    let r = one(&srv, "sign_in.failed");
    assert_eq!(r.target.id, alice);
    assert_eq!(id_of(&r, "method"), "password");
    assert_eq!(id_of(&r, "second_factor"), "code");
    assert_eq!(id_of(&r, "reason"), "wrong_code");
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());

    let ok = b
        .post("/signin/code", &[("csrf", &csrf), ("code", &right)])
        .await;
    assert_eq!(ok.status, 303, "{}", ok.body);
    let r = one(&srv, "sign_in.completed");
    assert_eq!(r.target.id, alice);
    assert_eq!(id_of(&r, "method"), "password");
    assert_eq!(id_of(&r, "second_factor"), "code");
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
}

#[tokio::test]
async fn an_emailed_code_is_recorded_when_it_passes_and_when_it_fails() {
    let srv = start_with(behind_proxy).await;
    let mailer = srv.mailer();
    Client::new(&srv.base, "tok-alice")
        .await
        .patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    let mut b = browser(&srv, CLIENT);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let to = "alice@example.org";
    let asked = b
        .post("/signin/email", &[("csrf", &csrf), ("email", to)])
        .await;
    assert_eq!(asked.status, 200, "{}", asked.body);
    let code = mailer.take()[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    let wrong = if code == "000000" { "111111" } else { "000000" };

    let mut answers = Vec::new();
    for (email, code) in [
        (to, wrong),
        ("typed-name@example.org", wrong),
        (to, code.as_str()),
    ] {
        let fields = [("csrf", csrf.as_str()), ("email", email), ("code", code)];
        answers.push(b.post("/signin/email", &fields).await.status);
    }
    assert_eq!(answers, [401, 401, 303]);

    let alice = user_id(&srv, "alice");
    let failed = records(&srv, "sign_in.failed");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert_eq!(failed[0].target.id, alice);
    assert_eq!(failed[1].target.id, "unknown");
    for r in &failed {
        assert_eq!(id_of(r, "method"), "email_code");
        assert_eq!(id_of(r, "reason"), "wrong_code");
        assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
    }
    let ok = one(&srv, "sign_in.completed");
    assert_eq!(ok.target.id, alice);
    assert_eq!(id_of(&ok, "method"), "email_code");
    assert!(!format!("{:?}", all(&srv)).contains("typed"));
}

#[tokio::test]
async fn a_token_exchange_is_recorded_with_its_device_when_it_passes() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let issued = one(&srv, "authorization_code.issued");
    assert_eq!(issued.target.id, s.user_id);
    let r = one(&srv, "token_exchange.completed");
    assert_eq!(r.actor, Actor::User(s.user_id.clone()));
    assert_eq!(
        (&*r.target.kind, &*r.target.id),
        ("device", s.device_id.as_str())
    );
    assert_eq!(r.device.as_deref(), Some(s.device_id.as_str()));
    assert_eq!(id_of(&r, "method"), "password");
    assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
    let text = format!("{:?}", all(&srv));
    assert!(!text.contains(&s.access) && !text.contains(&s.refresh));
    assert!(!text.contains("Test laptop"));
}

#[tokio::test]
async fn a_failed_token_exchange_is_recorded_once() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let verifier = auth_req().pkce.verifier;
    let r = exchange(&srv, "typed-code", &verifier, REDIRECT).await;
    assert_eq!(r.status, 400);
    let r = one(&srv, "token_exchange.failed");
    assert_eq!(r.actor, Actor::System);
    assert_eq!((&*r.target.kind, &*r.target.id), ("account", "unknown"));
    assert_eq!(r.outcome, Outcome::Denied);
    assert_eq!(id_of(&r, "method"), "authorization_code");
    assert_eq!(id_of(&r, "reason"), "invalid_code");
    assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
    assert!(!format!("{:?}", all(&srv)).contains("typed"));

    // The right code with another verifier names the account.
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let r = exchange(&srv, &q["code"], &auth_req().pkce.verifier, &req.redirect).await;
    assert_eq!(r.status, 400);
    let failed = records(&srv, "token_exchange.failed");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert_eq!(failed[1].target.id, user_id(&srv, "alice"));
    assert_eq!(id_of(&failed[1], "reason"), "code_mismatch");
}

#[tokio::test]
async fn a_reused_code_or_refresh_token_is_recorded_with_the_device_it_ends() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let first = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    let a = Signed::from(&first);
    let again = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(again.status, 400);
    let b = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    assert_eq!(refresh(&srv, &b.refresh).await.status, 200);
    assert_eq!(refresh(&srv, &b.refresh).await.status, 400);

    let failed = records(&srv, "token_exchange.failed");
    assert_eq!(failed.len(), 2, "{failed:?}");
    for (r, s, method, reason) in [
        (&failed[0], &a, "authorization_code", "code_reused"),
        (&failed[1], &b, "refresh_token", "refresh_reused"),
    ] {
        assert_eq!(r.target.id, s.user_id);
        assert_eq!(r.device.as_deref(), Some(s.device_id.as_str()));
        assert_eq!(id_of(r, "method"), method);
        assert_eq!(id_of(r, "reason"), reason);
        assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
    }
}

#[tokio::test]
async fn throttled_attempts_become_one_record_with_a_count() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| {
        behind_proxy(c);
        c.auth.throttle.free_address = 3;
    })
    .await;
    let mut checked = 0;
    let mut refused = 0;
    for n in 0..20 {
        let who = format!("nobody{n}@example.org");
        match password(&srv, CLIENT, &who, "not the password")
            .await
            .1
            .status
        {
            401 => checked += 1,
            429 => refused += 1,
            other => panic!("unexpected status {other}"),
        }
    }
    assert!(refused >= 10, "{refused}");
    assert_eq!(records(&srv, "sign_in.failed").len(), checked);
    assert!(records(&srv, "sign_in.throttled").is_empty());

    // Another address says nothing about this one.
    password(
        &srv,
        "198.51.100.9",
        "nobody@example.org",
        "not the password",
    )
    .await;
    assert!(records(&srv, "sign_in.throttled").is_empty());

    srv.advance(&clk, 1000);
    password(&srv, CLIENT, "nobody@example.org", "not the password").await;
    let r = one(&srv, "sign_in.throttled");
    assert_eq!(r.actor, Actor::System);
    assert_eq!((&*r.target.kind, &*r.target.id), ("account", "unknown"));
    assert_eq!(r.outcome, Outcome::Denied);
    assert_eq!(r.counts.get("attempts"), Some(&refused));
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
}

#[tokio::test]
async fn an_address_that_never_returns_is_summarised_by_housekeeping() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| {
        behind_proxy(c);
        c.auth.throttle.free_address = 1;
    })
    .await;
    for n in 0..6 {
        password(&srv, CLIENT, &format!("nobody{n}"), "not the password").await;
    }
    srv.advance(&clk, 2 * 3600);
    let r = eventually(&srv, "sign_in.throttled").await;
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0].source_ip, CLIENT.parse::<IpAddr>().ok());
}

/// The records called `action` once there is one.
async fn eventually(srv: &TestServer, action: &str) -> Vec<NewAction> {
    for _ in 0..200 {
        let r = records(srv, action);
        if !r.is_empty() {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no record of {action}: {:?}", all(srv));
}

#[tokio::test]
async fn a_personal_token_is_recorded_when_created_revoked_and_expired() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let alice = user_id(&srv, "alice");
    let mut made = Vec::new();
    for name in ["typed-name-one", "typed-name-two"] {
        let scopes = common::sc::of(&[common::sc::READS]);
        let body = json!({ "name": name, "scopes": scopes, "expires_in_s": 3600 });
        let r = a.post_json("/v1/me/tokens", &body).await;
        r.expect(201);
        made.push(r.json());
    }
    let id = |n: usize| made[n]["id"].as_str().unwrap().to_owned();
    a.delete(&format!("/v1/me/tokens/{}", id(0)))
        .await
        .expect(204);

    let created = records(&srv, "token.created");
    assert_eq!(created.len(), 2, "{created:?}");
    let revoked = one(&srv, "token.revoked");
    for (r, token) in [
        (&created[0], id(0)),
        (&created[1], id(1)),
        (&revoked, id(0)),
    ] {
        assert_eq!(r.actor, Actor::User(alice.clone()));
        assert_eq!((&*r.target.kind, &*r.target.id), ("token", token.as_str()));
        assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
    }

    // Only the live token expires, and only once.
    srv.advance(&clk, 2 * 3600);
    let expired = eventually(&srv, "token.expired").await;
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert_eq!(expired[0].actor, Actor::System);
    assert_eq!(expired[0].target.id, id(1));
    assert_eq!(id_of(&expired[0], "account"), alice);

    let text = format!("{:?}", all(&srv));
    assert!(!text.contains("typed"), "{text}");
    for t in &made {
        assert!(!text.contains(t["token"].as_str().unwrap()));
        assert!(!text.contains(t["prefix"].as_str().unwrap()));
    }
}
