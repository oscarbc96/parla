//! The per-address throttle: what other sites send does not count against an
//! address, an attempt that succeeds leaves its counter as it was, and
//! guessing stays limited.

use test_support as common;

use common::auth::*;
use common::http::{Client, TestServer};
use serde_json::json;
use server_http::Config;
use server_http::store::ManualClock;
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
