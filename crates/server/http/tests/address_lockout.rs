//! The per-address throttle: what other sites send does not count against an
//! address, an attempt that succeeds leaves its counter as it was, and
//! guessing stays limited.

use test_support as common;

use common::accounts::invite_token;
use common::auth::*;
use common::http::{Client, TestServer};
use common::new_user;
use serde_json::json;
use server_http::Config;
use server_http::auth::CapturingMailer;
use server_http::store::{ManualClock, sql};
use std::sync::Arc;

/// Failures an address has in these tests.
const FREE: u32 = 3;

fn few(c: &mut Config) {
    c.auth.throttle.free_address = FREE;
}

/// A server with a signed-in member and a counter that starts at nothing:
/// the attempts of the sign-in itself are long over.
async fn signed_in() -> (Arc<ManualClock>, TestServer, Signed) {
    let clk = clock();
    let srv = start_clocked(clk.clone(), few).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    srv.advance(&clk, 200);
    (clk, srv, s)
}

async fn password(srv: &TestServer, who: &str, pw: &str) -> u16 {
    let mut b = Browser::new(srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let fields = [("csrf", &*csrf), ("identifier", who), ("password", pw)];
    b.post("/signin", &fields).await.status
}

/// A wrong password for an account nobody else tries, so that only the
/// address is counted.
async fn guess(srv: &TestServer, n: u32) -> u16 {
    password(srv, &format!("nobody{n}"), "wrong password").await
}

const BAD_REFRESH: &[(&str, &str)] = &[
    ("grant_type", "refresh_token"),
    ("client_id", "parla-desktop"),
    ("refresh_token", "unknown"),
];
const BAD_CODE: &[(&str, &str)] = &[
    ("grant_type", "authorization_code"),
    ("client_id", "parla-desktop"),
    ("code", "unknown"),
    (
        "code_verifier",
        "0123456789012345678901234567890123456789012",
    ),
];
const BAD_REVOKE: &[(&str, &str)] = &[("token", "unknown")];

async fn requests_of_another_site_do_not_count(path: &str, body: &[(&str, &str)]) {
    for headers in [
        &[("origin", "https://elsewhere.example")][..],
        &[("origin", "null"), ("sec-fetch-site", "cross-site")][..],
        &[("sec-fetch-site", "same-site")][..],
    ] {
        let (_clk, srv, s) = signed_in().await;
        Client::new(&srv.base, "tok-alice")
            .await
            .patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
            .await
            .expect(200);
        let _mailer = srv.mailer();
        let mut other = Browser::new(&srv);
        other.with_headers(headers);
        let mut answers = Vec::new();
        for _ in 0..2 * FREE {
            answers.push(other.post(path, body).await.status);
        }

        assert_eq!(guess(&srv, 0).await, 401, "{path} {headers:?}");
        assert_eq!(refresh(&srv, &s.refresh).await.status, 200, "{path}");
        let mut b = Browser::new(&srv);
        let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
        let mail = [("csrf", &*csrf), ("email", "alice@example.org")];
        assert_eq!(b.post("/signin/email", &mail).await.status, 200, "{path}");
        assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 303, "{path}");
        assert_eq!(answers, [403; 2 * FREE as usize], "{path} {headers:?}");
    }
}

#[tokio::test]
async fn refresh_requests_of_another_site_do_not_count() {
    requests_of_another_site_do_not_count("/oauth/token", BAD_REFRESH).await;
}

#[tokio::test]
async fn code_requests_of_another_site_do_not_count() {
    requests_of_another_site_do_not_count("/oauth/token", BAD_CODE).await;
}

#[tokio::test]
async fn revocations_of_another_site_do_not_count() {
    requests_of_another_site_do_not_count("/oauth/revoke", BAD_REVOKE).await;
}

/// Invite links are opened from mail and chat, so a page may link to them;
/// unknown ones only count against invites.
#[tokio::test]
async fn unknown_invite_links_do_not_stop_a_sign_in() {
    let (_clk, srv, s) = signed_in().await;
    let mut b = Browser::new(&srv);
    b.with_headers(&[
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
    ]);
    let mut last = 0;
    for n in 0..2 * FREE {
        last = b.get(&format!("/invite/unknown{n}")).await.status;
    }
    assert_eq!(last, 429, "guessing invites stays limited");
    assert_eq!(guess(&srv, 0).await, 401);
    assert_eq!(refresh(&srv, &s.refresh).await.status, 200);
}

/// Opening links and posting the form are guesses at the same thing.
#[tokio::test]
async fn invite_links_and_invite_forms_share_a_limit() {
    let (_clk, srv, _) = signed_in().await;
    let mut b = Browser::new(&srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    for n in 0..=FREE {
        let p = b.get(&format!("/invite/unknown{n}")).await;
        assert_eq!(p.status, 404);
    }
    let p = b.post("/invite/unknown", &[("csrf", &csrf)]).await;
    assert_eq!(p.status, 429);
}

/// Native apps and command line clients send no `Origin`; the browser app
/// sends the server's own.
#[tokio::test]
async fn the_apps_still_reach_the_token_endpoints_and_still_count() {
    for own in [false, true] {
        for (path, body, refused) in [
            ("/oauth/token", BAD_REFRESH, 400),
            ("/oauth/revoke", BAD_REVOKE, 200),
        ] {
            let (clk, srv, s) = signed_in().await;
            let mut app = Browser::new(&srv);
            let origin = app.origin().to_owned();
            if own {
                app.with_headers(&[("origin", &origin), ("sec-fetch-site", "same-origin")]);
            }
            let good = [
                ("grant_type", "refresh_token"),
                ("client_id", "parla-desktop"),
                ("refresh_token", s.refresh.as_str()),
            ];
            let p = app.post("/oauth/token", &good).await;
            assert_eq!(p.status, 200, "{}", p.body);
            srv.advance(&clk, 200);
            for _ in 0..=FREE {
                assert_eq!(app.post(path, body).await.status, refused, "{path}");
            }
            assert_eq!(app.post(path, body).await.status, 429, "{path}");
            assert_eq!(guess(&srv, 0).await, 429, "{path}");
        }
    }
}

/// An address past its free failures whose lock-out has run out.
async fn past_the_limit(clk: &ManualClock, srv: &TestServer) {
    for n in 0..=FREE {
        assert_eq!(guess(srv, n).await, 401);
    }
    assert_eq!(guess(srv, 90).await, 429, "locked");
    srv.advance(clk, 3);
}

/// The counter is where [`past_the_limit`] left it: free to try once, and
/// that failure starts the next, doubled lock-out of 4 seconds.
async fn as_it_was(clk: &ManualClock, srv: &TestServer) {
    assert_eq!(guess(srv, 91).await, 401, "a success is no failure");
    srv.advance(clk, 3);
    assert_eq!(guess(srv, 92).await, 429, "a success forgets no failure");
    srv.advance(clk, 2);
    assert_eq!(guess(srv, 93).await, 401);
}

#[tokio::test]
async fn a_refresh_does_not_renew_a_lock_out() {
    let (clk, srv, s) = signed_in().await;
    past_the_limit(&clk, &srv).await;
    assert_eq!(refresh(&srv, &s.refresh).await.status, 200);
    as_it_was(&clk, &srv).await;
}

#[tokio::test]
async fn a_password_sign_in_does_not_renew_a_lock_out() {
    let (clk, srv, _) = signed_in().await;
    past_the_limit(&clk, &srv).await;
    assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 303);
    as_it_was(&clk, &srv).await;
}

#[tokio::test]
async fn attempts_that_succeed_never_lock_an_address() {
    let (_clk, srv, mut s) = signed_in().await;
    for n in 0..4 * FREE {
        let r = refresh(&srv, &s.refresh).await;
        assert_eq!(r.status, 200, "refresh {n}");
        s = Signed::from(&r);
        let status = password(&srv, "alice", GOOD_PASSWORD).await;
        assert_eq!(status, 303, "sign-in {n}");
    }
    // They were no failures either: all of the free ones are left.
    for n in 0..=FREE {
        assert_eq!(guess(&srv, n).await, 401);
    }
    assert_eq!(guess(&srv, 9).await, 429);
}

#[tokio::test]
async fn an_account_of_ones_own_buys_no_more_guesses() {
    let (_clk, srv, _) = signed_in().await;
    for n in 0..FREE {
        assert_eq!(guess(&srv, n).await, 401);
        assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 303);
    }
    assert_eq!(guess(&srv, FREE).await, 401);
    assert_eq!(guess(&srv, 9).await, 429);
    assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 429);
}

/// The failures an address has where nothing is configured.
const DEFAULT_FREE: u32 = 30;

/// Lets everyone sign in with an emailed code; what the server sends.
async fn codes_by_mail(srv: &TestServer) -> Arc<CapturingMailer> {
    let mailer = srv.mailer();
    Client::new(&srv.base, "tok-alice")
        .await
        .patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
        .await
        .expect(200);
    mailer
}

/// The only mail sent since the last look.
fn the_mail(mailer: &CapturingMailer) -> String {
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    sent[0].body.clone()
}

/// A browser that asked for a code for `email`, its CSRF token and the answer.
async fn ask_for_code(srv: &TestServer, email: &str) -> (Browser, String, u16) {
    let mut b = Browser::new(srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let fields = [("csrf", &*csrf), ("email", email)];
    let status = b.post("/signin/email", &fields).await.status;
    (b, csrf, status)
}

/// Signs `email` in with the code of a mail; the answers to both forms.
async fn code_sign_in(srv: &TestServer, mailer: &CapturingMailer, email: &str) -> (u16, u16) {
    let (mut b, csrf, asked) = ask_for_code(srv, email).await;
    if asked != 200 {
        return (asked, 0);
    }
    let mail = the_mail(mailer);
    let code = mail
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    let fields = [("csrf", &*csrf), ("email", email), ("code", code)];
    (asked, b.post("/signin/email", &fields).await.status)
}

#[tokio::test]
async fn many_people_sign_in_with_a_code_from_one_address() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mailer = codes_by_mail(&srv).await;
    srv.advance(&clk, 200);
    for n in 0..DEFAULT_FREE + 5 {
        let who = format!("person{n}");
        srv.storage().create_user(new_user(&who)).unwrap();
        let answers = code_sign_in(&srv, &mailer, &format!("{who}@example.org")).await;
        assert_eq!(answers, (200, 303), "{who}");
    }
    assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 303);
    assert_eq!(refresh(&srv, &s.refresh).await.status, 200);
}

/// A right code takes back what its own request counted, and nothing else.
#[tokio::test]
async fn a_right_code_leaves_the_failures_of_others() {
    let (_clk, srv, _) = signed_in().await;
    let mailer = codes_by_mail(&srv).await;
    assert_eq!(guess(&srv, 0).await, 401);
    let (_b, _, asked) = ask_for_code(&srv, "bob@example.org").await;
    assert_eq!(asked, 200);
    the_mail(&mailer);
    let answers = code_sign_in(&srv, &mailer, "alice@example.org").await;
    assert_eq!(answers, (200, 303));
    // Two of the free failures are gone: the guess and Bob's request.
    assert_eq!(guess(&srv, 1).await, 401);
    assert_eq!(guess(&srv, 2).await, 401);
    assert_eq!(guess(&srv, 3).await, 429);
}

#[tokio::test]
async fn asking_for_codes_without_entering_one_is_locked_as_before() {
    let (clk, srv, _) = signed_in().await;
    let mailer = codes_by_mail(&srv).await;
    for n in 0..=FREE {
        // Longer than an attempt without an answer counts: these are failures.
        srv.advance(&clk, 200);
        let (_, _, asked) = ask_for_code(&srv, &format!("nobody{n}@example.org")).await;
        assert_eq!(asked, 200, "request {n}");
    }
    let (_, _, asked) = ask_for_code(&srv, "alice@example.org").await;
    assert_eq!(asked, 429);
    assert!(mailer.take().is_empty());
    assert_eq!(guess(&srv, 0).await, 429);
}

/// Asks for a mail to reset the password of `email`.
async fn ask_for_reset(srv: &TestServer, email: &str) -> u16 {
    let mut b = Browser::new(srv);
    let csrf = b.get("/reset").await.csrf();
    let fields = [("csrf", &*csrf), ("email", email)];
    b.post("/reset", &fields).await.status
}

#[tokio::test]
async fn many_people_reset_their_password_from_one_address() {
    let (clk, srv, s) = signed_in().await;
    let mailer = srv.mailer();
    for n in 0..2 * FREE {
        let who = format!("person{n}");
        srv.storage().create_user(new_user(&who)).unwrap();
        let asked = ask_for_reset(&srv, &format!("{who}@example.org")).await;
        assert_eq!(asked, 200, "{who}");
        let mail = the_mail(&mailer);
        let link = mail.split_whitespace().find(|w| w.contains("/reset/"));
        let path = link.unwrap().strip_prefix(&srv.base).unwrap();
        // People take longer over it than an attempt without an answer counts.
        srv.advance(&clk, 200);
        let mut b = Browser::new(&srv);
        let csrf = b.get(path).await.csrf();
        let fields = [("csrf", &*csrf), ("password", "a brand new passphrase")];
        assert_eq!(b.post(path, &fields).await.status, 200, "{who}");
    }
    // None of the requests is left as a failure: a wrong password is only the
    // first one, and starts no delay.
    assert_eq!(guess(&srv, 0).await, 401);
    assert_eq!(password(&srv, "alice", GOOD_PASSWORD).await, 303);
    assert_eq!(refresh(&srv, &s.refresh).await.status, 200);
}

#[tokio::test]
async fn asking_for_resets_without_finishing_one_is_locked_as_before() {
    let (clk, srv, _) = signed_in().await;
    let _mailer = srv.mailer();
    for n in 0..=FREE {
        srv.advance(&clk, 200);
        let asked = ask_for_reset(&srv, &format!("nobody{n}@example.org")).await;
        assert_eq!(asked, 200, "request {n}");
    }
    assert_eq!(ask_for_reset(&srv, "alice@example.org").await, 429);
    assert_eq!(guess(&srv, 0).await, 429);
}

/// Sends the form of an invite link; the answer.
async fn accept(srv: &TestServer, token: &str, handle: &str) -> u16 {
    let mut b = Browser::new(srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let email = format!("{handle}@example.org");
    let fields = [
        ("csrf", &*csrf),
        ("handle", handle),
        ("email", &email),
        ("password", GOOD_PASSWORD),
    ];
    b.post(&format!("/invite/{token}"), &fields).await.status
}

/// The form says whether a handle is taken, so answers without an account
/// made count, however good the link is.
#[tokio::test]
async fn refused_invite_forms_keep_counting() {
    let (_clk, srv, _) = signed_in().await;
    let a = Client::new(&srv.base, "tok-alice").await;
    let token = invite_token(&a, json!({ "role": "member" })).await;
    for n in 0..=FREE {
        assert_eq!(accept(&srv, &token, "bob").await, 409, "form {n}");
    }
    assert_eq!(accept(&srv, &token, "bob").await, 429);
    assert_eq!(guess(&srv, 0).await, 429);
}

#[tokio::test]
async fn accepted_invites_do_not_count() {
    let (_clk, srv, _) = signed_in().await;
    let a = Client::new(&srv.base, "tok-alice").await;
    for n in 0..2 * FREE {
        let token = invite_token(&a, json!({ "role": "member" })).await;
        let who = format!("person{n}");
        assert_eq!(accept(&srv, &token, &who).await, 200, "{who}");
    }
    assert_eq!(guess(&srv, 0).await, 401);
}

/// Revoking the same token again ends nothing.
#[tokio::test]
async fn only_the_first_revocation_of_a_token_does_not_count() {
    let (_clk, srv, s) = signed_in().await;
    let mut app = Browser::new(&srv);
    let token = [("token", s.refresh.as_str())];
    for n in 0..=FREE + 1 {
        let p = app.post("/oauth/revoke", &token).await;
        assert_eq!(p.status, 200, "revocation {n}");
    }
    assert_eq!(app.post("/oauth/revoke", &token).await.status, 429);
}

#[tokio::test]
async fn refused_setup_forms_keep_counting() {
    let srv = start_empty(few).await;
    let mut b = Browser::new(&srv);
    let csrf = b.get("/setup").await.csrf();
    let fields = [
        ("csrf", &*csrf),
        ("setup_token", "setup-token-for-tests"),
        ("handle", "ada"),
    ];
    for n in 0..=FREE {
        assert_eq!(b.post("/setup", &fields).await.status, 400, "form {n}");
    }
    assert_eq!(b.post("/setup", &fields).await.status, 429);
}

/// Asks for the code of a sign-up and sends the form with it; the answer.
async fn sign_up(srv: &TestServer, mailer: &CapturingMailer, n: u32, handle: &str) -> u16 {
    let mut b = Browser::new(srv);
    let csrf = b.get("/signup").await.csrf();
    let email = format!("walk{n}@example.org");
    let mut fields = vec![("csrf", &*csrf), ("email", &*email)];
    assert_eq!(b.post("/signup", &fields).await.status, 200);
    let mail = the_mail(mailer);
    let code = mail
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    fields.extend([
        ("handle", handle),
        ("password", GOOD_PASSWORD),
        ("code", code),
    ]);
    b.post("/signup", &fields).await.status
}

/// Like an invite form: a right code does not pay for a look at which handles
/// are taken.
#[tokio::test]
async fn refused_sign_up_forms_with_a_right_code_keep_counting() {
    let (_clk, srv, _) = signed_in().await;
    let open = sql(&*srv.storage()).set_auth_setting("signup", "open");
    open.unwrap();
    let mailer = srv.mailer();
    // The request for the code counts, and so does the form.
    for n in 0..2 {
        assert_eq!(sign_up(&srv, &mailer, n, "bob").await, 409, "form {n}");
    }
    assert_eq!(guess(&srv, 0).await, 429);
}

#[tokio::test]
async fn sign_up_forms_that_make_an_account_do_not_count() {
    let (_clk, srv, _) = signed_in().await;
    let open = sql(&*srv.storage()).set_auth_setting("signup", "open");
    open.unwrap();
    let mailer = srv.mailer();
    // Only the requests for the codes do.
    for n in 0..FREE {
        let who = format!("walker{n}");
        assert_eq!(sign_up(&srv, &mailer, n, &who).await, 200, "{who}");
    }
    assert_eq!(guess(&srv, 0).await, 401);
    assert_eq!(guess(&srv, 1).await, 429);
}

/// A sign-in with an emailed code is a success too: it does not make what
/// others left unanswered count for longer.
#[tokio::test]
async fn code_sign_ins_do_not_keep_unanswered_attempts() {
    let (clk, srv, _) = signed_in().await;
    let mailer = codes_by_mail(&srv).await;
    let a = Client::new(&srv.base, "tok-alice").await;
    let token = invite_token(&a, json!({ "role": "member" })).await;
    for n in 0..FREE - 1 {
        assert_eq!(accept(&srv, &token, "bob").await, 409, "form {n}");
    }
    for n in 0..5 {
        srv.advance(&clk, 60);
        let answers = code_sign_in(&srv, &mailer, "alice@example.org").await;
        assert_eq!(answers, (200, 303), "sign-in {n}");
    }
    for n in 0..=FREE {
        assert_eq!(guess(&srv, n).await, 401, "guess {n}");
    }
    assert_eq!(guess(&srv, 9).await, 429);
}
