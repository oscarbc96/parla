//! Passwords, throttling, no account enumeration, reset by email, CSRF on
//! every form, and emailed sign-in codes as an organisation setting.

use test_support as common;

use common::accounts::PW;
use common::auth::*;
use common::http::TestServer;
use parla_server::auth::{ArgonParams, CapturingMailer, Throttle, ThrottleConfig};
use parla_server::store::sql;
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::sync::Arc;

async fn server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    srv
}

/// A browser at the sign-in page of a fresh authorisation request.
async fn at_sign_in(srv: &TestServer) -> (Browser, String) {
    let mut b = Browser::new(srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200);
    let csrf = p.csrf();
    (b, csrf)
}

async fn attempt(b: &mut Browser, csrf: &str, login: &str, pw: &str) -> Page {
    b.post(
        "/signin",
        &[("csrf", csrf), ("identifier", login), ("password", pw)],
    )
    .await
}

#[tokio::test]
async fn password_policy_on_change() {
    let srv = server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = a.raw(&srv);
    let change =
        |new: &str| serde_json::json!({ "current_password": GOOD_PASSWORD, "new_password": new });
    for weak in [
        "short",
        "123456789",
        "password123",
        "Password123",
        "1234567890",
        "aaaaaaaaaaaa",
        "alice",
    ] {
        let r = c.post_json("/v1/me/password", &change(weak)).await;
        assert_eq!(r.status, 400, "{weak}");
        assert_eq!(r.error().error.detail["field"], "new_password");
    }
    c.post_json("/v1/me/password", &change("a long enough passphrase"))
        .await
        .expect(204);
}

#[tokio::test]
async fn changing_the_password_needs_the_current_one_and_ends_other_sessions() {
    let srv = server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let other = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = other.client(&srv).await.live().await;
    let c = a.raw(&srv);
    let r = c
        .post_json(
            "/v1/me/password",
            &serde_json::json!({ "current_password": "wrong wrong wrong", "new_password": "brand new passphrase" }),
        )
        .await;
    assert_eq!(r.status, 403);
    c.post_json(
        "/v1/me/password",
        &serde_json::json!({ "current_password": GOOD_PASSWORD, "new_password": "brand new passphrase" }),
    )
    .await
    .expect(204);
    c.get("/v1/session").await.expect(200);
    other
        .raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(ws.close_code().await, Some(4003));
    // The old password no longer signs in; the new one does.
    let (mut b, csrf) = at_sign_in(&srv).await;
    assert_eq!(
        attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await.status,
        401
    );
    let s = sign_in(&srv, "alice", "brand new passphrase").await;
    s.raw(&srv).get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn wrong_passwords_back_off_exponentially_per_account() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (mut b, csrf) = at_sign_in(&srv).await;
    for _ in 0..6 {
        assert_eq!(
            attempt(&mut b, &csrf, "alice", "not the password")
                .await
                .status,
            401
        );
    }
    let p = attempt(&mut b, &csrf, "alice", "not the password").await;
    assert_eq!(p.status, 429);
    assert_eq!(p.header("retry-after"), "2");
    // Even the right password waits.
    assert_eq!(
        attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await.status,
        429
    );
    srv.advance(&clk, 3);
    // The wait doubles with the next failure.
    assert_eq!(
        attempt(&mut b, &csrf, "alice", "still wrong here")
            .await
            .status,
        401
    );
    let p = attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await;
    assert_eq!(p.status, 429);
    assert_eq!(p.header("retry-after"), "4");
    srv.advance(&clk, 5);
    // A success clears the account's history.
    assert_eq!(
        attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await.status,
        303
    );
    let (mut b2, csrf2) = at_sign_in(&srv).await;
    assert_eq!(
        attempt(&mut b2, &csrf2, "alice", "wrong again!")
            .await
            .status,
        401
    );
    assert_eq!(
        attempt(&mut b2, &csrf2, "alice", GOOD_PASSWORD)
            .await
            .status,
        303
    );
}

#[tokio::test]
async fn throttling_is_per_account_not_global() {
    let srv = server().await;
    let (mut b, csrf) = at_sign_in(&srv).await;
    for _ in 0..7 {
        attempt(&mut b, &csrf, "alice", "not the password").await;
    }
    assert_eq!(
        attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await.status,
        429
    );
    assert_eq!(
        attempt(&mut b, &csrf, "bob", GOOD_PASSWORD).await.status,
        303
    );
}

#[tokio::test]
async fn one_address_guessing_many_accounts_is_slowed_down() {
    let srv = start_with(|c| c.auth.throttle.free_address = 3).await;
    let (mut b, csrf) = at_sign_in(&srv).await;
    for k in 0..4 {
        let p = attempt(&mut b, &csrf, &format!("nobody{k}"), "whatever whatever").await;
        assert_eq!(p.status, 401);
    }
    let p = attempt(&mut b, &csrf, "nobody-else", "whatever whatever").await;
    assert_eq!(p.status, 429);
}

#[tokio::test]
async fn unknown_users_look_exactly_like_wrong_passwords() {
    let srv = server().await;
    let (mut b1, c1) = at_sign_in(&srv).await;
    let (mut b2, c2) = at_sign_in(&srv).await;
    let wrong = attempt(&mut b1, &c1, "alice", "not the password").await;
    let ghost = attempt(&mut b2, &c2, "ghost", "not the password").await;
    assert_eq!(wrong.status, ghost.status);
    assert_eq!(wrong.status, 401);
    // Same page, apart from the identifier the user typed.
    assert_eq!(
        wrong.normalised().replace("alice", "NAME"),
        ghost.normalised().replace("ghost", "NAME")
    );
    for h in ["content-type", "content-security-policy", "cache-control"] {
        assert_eq!(wrong.header(h), ghost.header(h));
    }
    // And the same lock-out, with the same wait.
    let mut last = (0, String::new(), String::new());
    for (login, key) in [("alice", 0), ("ghost", 1)] {
        let (mut b, csrf) = at_sign_in(&srv).await;
        for _ in 0..6 {
            attempt(&mut b, &csrf, login, "not the password").await;
        }
        let p = attempt(&mut b, &csrf, login, "not the password").await;
        if key == 0 {
            last = (p.status, p.header("retry-after"), p.normalised());
        } else {
            assert_eq!((p.status, p.header("retry-after"), p.normalised()), last);
        }
    }
}

#[tokio::test]
async fn unknown_users_cost_the_same_work() {
    // The unknown path verifies against a dummy hash; both paths take a
    // comparable time (here, within a generous factor: no instant answer).
    let srv = server().await;
    let time = |login: &'static str| {
        let srv = &srv;
        async move {
            let (mut b, csrf) = at_sign_in(srv).await;
            let t = std::time::Instant::now();
            attempt(&mut b, &csrf, login, "not the password").await;
            t.elapsed()
        }
    };
    let mut known = std::time::Duration::ZERO;
    let mut unknown = std::time::Duration::ZERO;
    for _ in 0..5 {
        known += time("alice").await;
        unknown += time("ghost").await;
    }
    assert!(
        unknown * 3 > known,
        "unknown {unknown:?} vs known {known:?}"
    );
}

#[test]
fn the_throttle_map_is_bounded() {
    let f = common::fx();
    let s: &dyn parla_server::store::Storage = &*f.s;
    let t = Throttle::new(ThrottleConfig {
        cap: 50,
        ..ThrottleConfig::default()
    });
    for k in 0..1000u64 {
        t.fail(s, &format!("acct:{k}"), 1_000_000 + k, 0);
        // Locked entries are kept, up to twice the cap.
        assert!(t.len(s) <= 100);
    }
    assert!(!t.is_empty(s));
    // Recent lock-outs survive the eviction of old entries.
    assert!(t.check(s, "acct:999", 1_000_000 + 999).is_err());
}

#[tokio::test]
async fn every_form_post_needs_the_session_and_its_csrf_token() {
    let srv = server().await;
    // No cookie at all.
    let mut b = Browser::new(&srv);
    let p = b
        .post(
            "/signin",
            &[("identifier", "alice"), ("password", GOOD_PASSWORD)],
        )
        .await;
    assert_eq!(p.status, 403);
    // A cookie but no token, and a wrong token.
    let (mut b, csrf) = at_sign_in(&srv).await;
    let p = b
        .post(
            "/signin",
            &[("identifier", "alice"), ("password", GOOD_PASSWORD)],
        )
        .await;
    assert_eq!(p.status, 403);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", "forged"),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 403);
    assert!(p.headers.get("set-cookie").is_none());
    // A token from another session does not work either.
    let (_other, other_csrf) = at_sign_in(&srv).await;
    assert_ne!(csrf, other_csrf);
    let p = attempt(&mut b, &other_csrf, "alice", GOOD_PASSWORD).await;
    assert_eq!(p.status, 403);
    // The right pair works.
    assert_eq!(
        attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await.status,
        303
    );
    // The same holds for every other form.
    for path in [
        "/signin/code",
        "/oauth/continue",
        "/setup",
        "/reset",
        "/signup",
    ] {
        let mut b = Browser::new(&srv);
        assert_eq!(
            b.post(path, &[("code", "123456")]).await.status,
            403,
            "{path}"
        );
        let (mut b, _) = at_sign_in(&srv).await;
        assert_eq!(
            b.post(path, &[("code", "123456")]).await.status,
            403,
            "{path}"
        );
    }
    let mut b = Browser::new(&srv);
    assert_eq!(
        b.post("/invite/sometoken", &[("handle", "x")]).await.status,
        403
    );
    assert_eq!(
        b.post("/reset/sometoken", &[("password", "x")])
            .await
            .status,
        403
    );
}

#[tokio::test]
async fn the_session_cookie_changes_when_the_user_signs_in() {
    let srv = server().await;
    let (mut b, csrf) = at_sign_in(&srv).await;
    let before = b.cookie.clone();
    attempt(&mut b, &csrf, "alice", GOOD_PASSWORD).await;
    assert_ne!(b.cookie, before);
}

// ------------------------------------------------------------- reset by link

fn link_of(body: &str, what: &str) -> String {
    let word = body
        .split_whitespace()
        .find(|w| w.contains(what))
        .unwrap_or_else(|| panic!("no link in {body}"));
    word.to_owned()
}

#[tokio::test]
async fn reset_by_emailed_link() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let old = sign_in(&srv, "alice", GOOD_PASSWORD).await;

    let mut b = Browser::new(&srv);
    let p = b.get("/reset").await;
    assert_eq!(p.status, 200);
    let p = b
        .post(
            "/reset",
            &[("csrf", &p.csrf()), ("email", "alice@example.org")],
        )
        .await;
    assert_eq!(p.status, 200);
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "alice@example.org");
    let link = link_of(&sent[0].body, "/reset/");
    assert!(link.starts_with(&srv.base));
    let path = link.strip_prefix(&srv.base).unwrap().to_owned();

    // A weak password leaves the link usable.
    let p = b.get(&path).await;
    assert_eq!(p.status, 200);
    let weak = b
        .post(&path, &[("csrf", &p.csrf()), ("password", "short")])
        .await;
    assert_eq!(weak.status, 400);
    let done = b
        .post(
            &path,
            &[("csrf", &weak.csrf()), ("password", "a fresh passphrase")],
        )
        .await;
    assert_eq!(done.status, 200);
    // Everything signed in before is gone.
    old.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    // Single use.
    let again = b
        .post(
            &path,
            &[("csrf", &weak.csrf()), ("password", "another passphrase")],
        )
        .await;
    assert_eq!(again.status, 410);
    let s = sign_in(&srv, "alice", "a fresh passphrase").await;
    s.raw(&srv).get("/v1/session").await.expect(200);

    // Links expire.
    let mut b = Browser::new(&srv);
    let p = b.get("/reset").await;
    b.post(
        "/reset",
        &[("csrf", &p.csrf()), ("email", "alice@example.org")],
    )
    .await;
    let sent = mailer.take();
    let path = link_of(&sent[0].body, "/reset/")
        .strip_prefix(&srv.base)
        .unwrap()
        .to_owned();
    srv.advance(&clk, 3601);
    let p = b.get(&path).await;
    let p = b
        .post(
            &path,
            &[("csrf", &p.csrf()), ("password", "yet another passphrase")],
        )
        .await;
    assert_eq!(p.status, 410);
}

#[tokio::test]
async fn reset_requests_do_not_reveal_which_addresses_have_accounts() {
    let srv = server().await;
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let mut pages = vec![];
    for email in ["alice@example.org", "nobody@example.org"] {
        let mut b = Browser::new(&srv);
        let p = b.get("/reset").await;
        let p = b
            .post("/reset", &[("csrf", &p.csrf()), ("email", email)])
            .await;
        pages.push((p.status, p.body));
    }
    assert_eq!(pages[0], pages[1]);
    assert_eq!(mailer.sent().len(), 1);
}

#[tokio::test]
async fn reset_is_not_offered_without_email() {
    let srv = server().await;
    let mut b = Browser::new(&srv);
    assert_eq!(b.get("/reset").await.status, 404);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert!(!p.body.contains("Forgot your password"));
}

#[tokio::test]
async fn reset_link_for_a_deactivated_or_unknown_token_is_gone() {
    let srv = server().await;
    srv.state
        .auth
        .set_mailer(Arc::new(CapturingMailer::default()));
    let mut b = Browser::new(&srv);
    let p = b.get("/reset/forged-token").await;
    let p = b
        .post(
            "/reset/forged-token",
            &[("csrf", &p.csrf()), ("password", "a fresh passphrase")],
        )
        .await;
    assert_eq!(p.status, 410);
}

fn heavy(c: &mut parla_server::Config) {
    // This test floods from one address on purpose; the per-address cap on
    // anonymous browser sessions is covered in `sessions.rs`.
    c.auth.anon_sessions_per_addr = 0;
    c.auth.argon = ArgonParams {
        memory_kib: 32 * 1024,
        iterations: 3,
        lanes: 1,
    };
}

/// Gives `login` a password hashed with the server's (heavy) parameters.
fn give_heavy_password(srv: &TestServer, login: &str, pw: &str, p: &ArgonParams) {
    let phc = parla_server::auth::password::hash(p, pw).unwrap();
    let id = user_id(srv, login);
    sql(&*srv.storage())
        .set_credential(&id, "password", &phc)
        .unwrap();
}

/// One browser sign-in attempt; the HTTP status of the answer (0 when the
/// sign-in page itself was refused).
async fn signin_status(base: String, ident: String, pw: String) -> u16 {
    let mut b = Browser::at(&base);
    let p = b.get(&authorize_path(&auth_req())).await;
    if p.status != 200 {
        return p.status;
    }
    b.post(
        "/signin",
        &[
            ("csrf", &p.csrf()),
            ("identifier", &ident),
            ("password", &pw),
        ],
    )
    .await
    .status
}

async fn many(srv: &TestServer, n: usize, ident: impl Fn(usize) -> String) -> Vec<u16> {
    let mut tasks = vec![];
    for i in 0..n {
        tasks.push(tokio::spawn(signin_status(
            srv.base.clone(),
            ident(i),
            "wrong password here".into(),
        )));
    }
    let mut out = vec![];
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

#[tokio::test]
async fn concurrent_wrong_passwords_cannot_outrun_the_throttle() {
    let srv = start_with(heavy).await;
    give_heavy_password(&srv, "alice", PW, &srv.state.config.auth.argon);
    let codes = many(&srv, 40, |_| "alice".into()).await;
    let wrong = codes.iter().filter(|c| **c == 401).count();
    assert!(wrong <= 6, "{wrong} guesses were checked: {codes:?}");
}

#[tokio::test]
async fn forwarded_for_is_believed_only_from_a_trusted_proxy() {
    let srv = start_with(|c| {
        c.trusted_proxies = vec![parla_server::config::Cidr::parse("127.0.0.0/8").unwrap()];
    })
    .await;
    let hit = |xff: &'static str| {
        let base = srv.base.clone();
        async move {
            reqwest::Client::new()
                .post(format!("{base}/oauth/token"))
                .header("x-forwarded-for", xff)
                .form(&[
                    ("grant_type", "authorization_code"),
                    ("client_id", "parla-desktop"),
                    ("code", "nope"),
                    ("code_verifier", "x"),
                    ("redirect_uri", REDIRECT),
                ])
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    let mut last = 0;
    for _ in 0..40 {
        last = hit("5.5.5.5").await;
    }
    assert_eq!(last, 429, "the noisy client is throttled");
    assert_ne!(hit("6.6.6.6").await, 429, "another client is not");
}

#[tokio::test]
async fn handle_and_email_share_one_failure_budget() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    for i in 0..6 {
        let who = if i % 2 == 0 {
            "alice"
        } else {
            "alice@example.org"
        };
        assert_eq!(
            signin_status(srv.base.clone(), who.into(), "wrong password here".into()).await,
            401
        );
    }
    let right = signin_status(srv.base.clone(), "alice".into(), PW.into()).await;
    assert_eq!(right, 429, "the shared budget is spent");
}

#[tokio::test]
async fn a_flood_of_password_checks_is_answered_503_with_retry_after() {
    let srv = start_with(heavy).await;
    let codes = many(&srv, 120, |i| format!("nobody{i}")).await;
    assert!(codes.contains(&503), "no 503 in {codes:?}");
    assert!(
        codes.iter().all(|c| matches!(*c, 401 | 429 | 503)),
        "{codes:?}"
    );
    let r = reqwest::Client::new()
        .get(format!("{}/.well-known/parla", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn email_codes_are_an_organisation_setting_and_need_the_built_in_sign_in() {
    // Only an organisation owner turns it on, and not as a workspace setting.
    let srv = start().await;
    let _mail = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let r = a
        .patch_settings(&json!({ "email_code_sign_in": true }))
        .await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(
        b.patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
            .await
            .status,
        403
    );
    a.patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    let d: Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(d["auth"]["methods"].to_string().contains("email_code"));

    // With the built-in sign-in off, no email codes are offered or accepted.
    let srv = start_with(|c| c.auth.password_login = false).await;
    let _mail = srv.mailer();
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    let d: Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !d["auth"]["methods"].to_string().contains("email_code"),
        "{d}"
    );
    let mut br = Browser::new(&srv);
    let p = br.get(&authorize_path(&auth_req())).await;
    assert_eq!(
        br.post(
            "/signin/email",
            &[("csrf", &p.csrf()), ("email", "alice@example.org")]
        )
        .await
        .status,
        403
    );
}
