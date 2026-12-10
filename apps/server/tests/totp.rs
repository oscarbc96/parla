//! Time-based one-time codes and recovery codes; requiring a second factor
//! and throttling second-factor guesses.

use test_support as common;

use common::accounts::PW;
use common::auth::*;
use common::convs_people::SEC;
use common::http::{Client, TestServer};
use parla_server::auth::totp::{base32_decode, code_at, step_of};
use parla_server::store::{ManualClock, sql};
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

struct Fx {
    srv: TestServer,
    clk: Arc<ManualClock>,
}

impl Fx {
    async fn new() -> Self {
        let clk = clock();
        let srv = start_clocked(clk.clone(), |_| {}).await;
        give_password(&srv, "alice", GOOD_PASSWORD);
        Self { srv, clk }
    }

    fn step(&self) -> u64 {
        step_of(self.clk.now_us() / SEC)
    }

    fn advance(&self, secs: u64) {
        self.srv.advance(&self.clk, secs);
    }
}

fn code(secret: &[u8], step: u64) -> String {
    code_at(secret, step)
}

/// Starts enrolment and returns the secret.
async fn enrol(c: &Client) -> Vec<u8> {
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(200)
        .json();
    assert!(
        r["otpauth_uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );
    base32_decode(r["secret"].as_str().unwrap()).unwrap()
}

async fn confirm(c: &Client, code: &str) -> common::http::Resp {
    c.post_json("/v1/me/totp/confirm", &json!({ "code": code }))
        .await
}

/// Alice with a confirmed second factor: the secret and the recovery codes.
async fn with_totp(fx: &Fx) -> (Vec<u8>, Vec<String>, Signed) {
    let s = sign_in(&fx.srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(&fx.srv);
    let secret = enrol(&c).await;
    let r = confirm(&c, &code(&secret, fx.step()))
        .await
        .expect(200)
        .json();
    let codes = r["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    (secret, codes, s)
}

#[tokio::test]
async fn enrolment_needs_the_password_and_a_working_code() {
    let fx = Fx::new().await;
    let s = sign_in(&fx.srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(&fx.srv);
    c.post_json("/v1/me/totp", &json!({ "password": "wrong wrong wrong" }))
        .await
        .expect(403);
    let secret = enrol(&c).await;
    assert_eq!(secret.len(), 20);
    // Not on until confirmed.
    assert_eq!(
        c.get("/v1/me/totp").await.expect(200).json()["enabled"],
        false
    );
    confirm(&c, "000000").await.expect(403);
    let r = confirm(&c, &code(&secret, fx.step()))
        .await
        .expect(200)
        .json();
    let codes = r["recovery_codes"].as_array().unwrap();
    assert_eq!(codes.len(), 10);
    let mut seen: Vec<_> = codes
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 10);
    assert!(
        seen.iter()
            .all(|c| c.len() == 11 && c.as_bytes()[5] == b'-')
    );
    let st = c.get("/v1/me/totp").await.expect(200).json();
    assert_eq!(st["enabled"], true);
    assert_eq!(st["recovery_codes_left"], 10);
    // Already on: enrol again is refused until it is disabled.
    c.post_json("/v1/me/totp", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(409);
}

#[tokio::test]
async fn sign_in_asks_for_the_second_factor() {
    let fx = Fx::new().await;
    let (secret, _, _) = with_totp(&fx).await;
    fx.advance(30);
    // No code, wrong code.
    let req = auth_req();
    let mut b = Browser::new(&fx.srv);
    let p = b.get(&authorize_path(&req)).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 200);
    assert!(p.body.contains("authenticator"));
    // Password alone gives no code: the redirect has not happened.
    assert!(p.headers.get("location").is_none());
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", "000000")])
        .await;
    assert_eq!(p.status, 401);
    let p = b
        .post(
            "/signin/code",
            &[("csrf", &p.csrf()), ("code", &code(&secret, fx.step()))],
        )
        .await;
    assert_eq!(p.status, 303);
    // The continue step is only reachable after the second factor.
    let mut b2 = Browser::new(&fx.srv);
    let p = b2.get(&authorize_path(&req)).await;
    b2.post(
        "/signin",
        &[
            ("csrf", &p.csrf()),
            ("identifier", "alice"),
            ("password", GOOD_PASSWORD),
        ],
    )
    .await;
    assert_eq!(b2.get("/oauth/continue").await.status, 400);
}

#[tokio::test]
async fn a_used_step_cannot_be_replayed() {
    let fx = Fx::new().await;
    let (secret, _, _) = with_totp(&fx).await;
    // Enrolment used this step.
    let used = code(&secret, fx.step());
    let req = auth_req();
    let mut b = Browser::new(&fx.srv);
    let p = b.get(&authorize_path(&req)).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &used)])
        .await;
    assert_eq!(p.status, 401);
    // The next step works once.
    fx.advance(30);
    let next = code(&secret, fx.step());
    let s = sign_in_mfa(&fx.srv, "alice", GOOD_PASSWORD, Some(&next)).await;
    s.raw(&fx.srv).get("/v1/session").await.expect(200);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &next)])
        .await;
    assert_eq!(p.status, 401);
}

#[tokio::test]
async fn one_step_of_clock_drift_is_tolerated_no_more() {
    let fx = Fx::new().await;
    let s = sign_in(&fx.srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(&fx.srv);
    let secret = enrol(&c).await;
    let now = fx.step();
    // Two steps off is refused, one step off is fine.
    confirm(&c, &code(&secret, now - 2)).await.expect(403);
    confirm(&c, &code(&secret, now + 2)).await.expect(403);
    confirm(&c, &code(&secret, now - 1)).await.expect(200);
    // Now a code from the future (within the window) is accepted once, and
    // the step before it can no longer be used.
    let ahead = code(&secret, now + 1);
    let behind = code(&secret, now);
    let attempt = |c: String| {
        let fx = &fx;
        async move {
            let req = auth_req();
            let mut b = Browser::new(&fx.srv);
            let p = b.get(&authorize_path(&req)).await;
            let p = b
                .post(
                    "/signin",
                    &[
                        ("csrf", &p.csrf()),
                        ("identifier", "alice"),
                        ("password", GOOD_PASSWORD),
                    ],
                )
                .await;
            b.post("/signin/code", &[("csrf", &p.csrf()), ("code", &c)])
                .await
                .status
        }
    };
    assert_eq!(attempt(code(&secret, now + 2)).await, 401);
    assert_eq!(attempt(ahead.clone()).await, 303);
    assert_eq!(attempt(ahead).await, 401);
    assert_eq!(attempt(behind).await, 401);
}

#[tokio::test]
async fn recovery_codes_work_once_and_are_stored_hashed() {
    let fx = Fx::new().await;
    let (_, codes, s) = with_totp(&fx).await;
    let uid = s.user_id.clone();
    // The database holds no recovery code in the clear.
    let store = fx.srv.storage();
    for c in &codes {
        assert!(
            !sql(&*store)
                .consume_credential(&uid, "recovery", c)
                .unwrap()
        );
    }
    assert_eq!(
        sql(&*store).count_credentials(&uid, "recovery").unwrap(),
        10
    );
    // Upper case and a missing dash do not matter; each works once.
    let spoken = codes[0].to_uppercase().replace('-', " ");
    let s2 = sign_in_mfa(&fx.srv, "alice", GOOD_PASSWORD, Some(&spoken)).await;
    s2.raw(&fx.srv).get("/v1/session").await.expect(200);
    assert_eq!(sql(&*store).count_credentials(&uid, "recovery").unwrap(), 9);
    let req = auth_req();
    let mut b = Browser::new(&fx.srv);
    let p = b.get(&authorize_path(&req)).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &codes[0])])
        .await;
    assert_eq!(p.status, 401);
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &codes[1])])
        .await;
    assert_eq!(p.status, 303);
}

#[tokio::test]
async fn wrong_codes_are_throttled() {
    let fx = Fx::new().await;
    with_totp(&fx).await;
    let mut b = Browser::new(&fx.srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let csrf = p.csrf();
    for _ in 0..5 {
        assert_eq!(
            b.post("/signin/code", &[("csrf", &csrf), ("code", "111111")])
                .await
                .status,
            401
        );
    }
    // Five wrong codes burn the half-signed-in session.
    let p = b
        .post("/signin/code", &[("csrf", &csrf), ("code", "111111")])
        .await;
    assert_eq!(p.status, 403);
    // Entering the password again does not reset the second-factor budget:
    // one more guess, then the lock-out.
    let mut last = None;
    for _ in 0..2 {
        let mut b = Browser::new(&fx.srv);
        let p = b.get(&authorize_path(&auth_req())).await;
        let p = b
            .post(
                "/signin",
                &[
                    ("csrf", &p.csrf()),
                    ("identifier", "alice"),
                    ("password", GOOD_PASSWORD),
                ],
            )
            .await;
        last = Some(
            b.post("/signin/code", &[("csrf", &p.csrf()), ("code", "111111")])
                .await,
        );
    }
    let p = last.unwrap();
    assert_eq!(p.status, 429);
    assert!(p.headers.get("retry-after").is_some());
}

#[tokio::test]
async fn disabling_needs_the_password_and_a_code() {
    let fx = Fx::new().await;
    let (secret, codes, s) = with_totp(&fx).await;
    let c = s.raw(&fx.srv);
    fx.advance(30);
    let good = code(&secret, fx.step());
    let del = |pw: &str, code: &str| {
        let c = c.clone();
        let (pw, code) = (pw.to_owned(), code.to_owned());
        async move {
            c.send(
                reqwest::Method::DELETE,
                "/v1/me/totp",
                Some(serde_json::to_vec(&json!({ "password": pw, "code": code })).unwrap()),
            )
            .await
        }
    };
    del("wrong wrong wrong", &good).await.expect(403);
    del(GOOD_PASSWORD, "000000").await.expect(403);
    assert_eq!(c.get("/v1/me/totp").await.json()["enabled"], true);
    // A recovery code is enough to turn it off.
    del(GOOD_PASSWORD, &codes[3]).await.expect(204);
    let st: Value = c.get("/v1/me/totp").await.expect(200).json();
    assert_eq!(st["enabled"], false);
    assert_eq!(st["recovery_codes_left"], 0);
    // Sign-in has no second step any more.
    sign_in(&fx.srv, "alice", GOOD_PASSWORD).await;
}

/// Enrols and confirms a TOTP second factor for the dev-token client of `who`.
async fn enrol_confirmed(srv: &TestServer, who: &str) {
    give_password(srv, who, PW);
    let c = srv.client(who).await;
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": PW }))
        .await
        .expect(200)
        .json();
    let secret = parla_server::auth::totp::base32_decode(r["secret"].as_str().unwrap()).unwrap();
    let now_s = srv.state.clock.now_us() / 1_000_000;
    c.post_json(
        "/v1/me/totp/confirm",
        &json!({ "code": parla_server::auth::totp::code_at(&secret, parla_server::auth::totp::step_of(now_s)) }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn requiring_two_factor_holds_members_at_enrolment() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    // An owner without a second factor cannot turn the requirement on.
    give_password(&srv, "alice", PW);
    a.patch_json("/v1/admin/org", &json!({ "require_two_factor": true }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    enrol_confirmed(&srv, "alice").await;
    let org = a
        .patch_json("/v1/admin/org", &json!({ "require_two_factor": true }))
        .await
        .expect(200)
        .json();
    assert_eq!(org["require_two_factor"], true);
    // Bob has none: held. The enrolment steps and the session stay open.
    b.get(&b.wpath("/bootstrap"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let e = b.get(&b.wpath("/bootstrap")).await.error();
    assert_eq!(e.error.detail["policy"], "require_two_factor");
    b.get("/v1/session").await.expect(200);
    assert_eq!(
        b.get("/v1/me/totp").await.expect(200).json()["enabled"],
        false
    );
    // The enrolled owner is not held, and nobody may drop the last factor.
    a.get(&a.wpath("/bootstrap")).await.expect(200);
    a.send(
        reqwest::Method::DELETE,
        "/v1/me/totp",
        Some(serde_json::to_vec(&json!({ "password": PW, "code": "000000" })).unwrap()),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // Once bob enrols he is through.
    enrol_confirmed(&srv, "bob").await;
    b.get(&b.wpath("/bootstrap")).await.expect(200);
}

#[tokio::test]
async fn an_owner_held_at_enrolment_can_still_turn_the_requirement_off() {
    let srv = start().await;
    let a = srv.client("alice").await;
    enrol_confirmed(&srv, "alice").await;
    a.patch_json("/v1/admin/org", &json!({ "require_two_factor": true }))
        .await
        .expect(200);
    // The factor is lost behind the server's back (a restore, a reset).
    let id = user_id(&srv, "alice");
    parla_server::store::sql(&*srv.storage())
        .delete_credentials(&id, "totp")
        .unwrap();
    a.get(&a.wpath("/bootstrap"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let org = a
        .patch_json("/v1/admin/org", &json!({ "require_two_factor": false }))
        .await
        .expect(200)
        .json();
    assert_eq!(org["require_two_factor"], false);
    a.get(&a.wpath("/bootstrap")).await.expect(200);
}

#[tokio::test]
async fn too_many_second_factor_guesses_burn_the_half_signed_in_session() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    let a = srv.client("alice").await;
    let _ = a;
    // Enrol a second factor straight in the store.
    let id = user_id(&srv, "alice");
    let secret = "JBSWY3DPEHPK3PXP";
    sql(&*srv.storage())
        .set_credential(
            &id,
            "totp",
            &json!({ "secret": secret, "confirmed": true, "last_step": 0 }).to_string(),
        )
        .unwrap();
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", PW),
            ],
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    let mut csrf = p.csrf();
    let mut last = 0;
    for _ in 0..6 {
        let r = b
            .post("/signin/code", &[("csrf", &csrf), ("code", "000000")])
            .await;
        last = r.status;
        if r.status == 401 {
            csrf = r.csrf();
        }
    }
    // The session is gone: the form is refused as expired, not just throttled.
    assert!(
        last == 403 || last == 400,
        "after 6 wrong codes the session still answers {last}"
    );
}

#[tokio::test]
async fn requiring_a_second_factor_closes_open_sockets_of_members_without_one() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    give_password(&srv, "alice", PW);
    let r = a
        .post_json("/v1/me/totp", &json!({ "password": PW }))
        .await
        .expect(200)
        .json();
    let secret = parla_server::auth::totp::base32_decode(r["secret"].as_str().unwrap()).unwrap();
    let now_s = srv.state.clock.now_us() / 1_000_000;
    a.post_json(
        "/v1/me/totp/confirm",
        &json!({ "code": parla_server::auth::totp::code_at(&secret, parla_server::auth::totp::step_of(now_s)) }),
    )
    .await
    .expect(200);
    let mut eb = b.live().await;
    let mut ea = a.live().await;
    a.patch_json("/v1/admin/org", &json!({ "require_two_factor": true }))
        .await
        .expect(200);
    assert_eq!(eb.close_code().await, Some(4003));
    // The enrolled owner keeps the socket.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), ea.close_code())
            .await
            .is_err()
    );
}
