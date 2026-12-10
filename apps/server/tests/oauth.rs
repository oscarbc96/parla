//! The OAuth issuer, driven over HTTP as a native client does.

use test_support as common;

use common::auth::*;
use common::convs_people::SEC;
use common::http::{Client, TestServer};
use protocol::ErrorCode;
use serde_json::Value;

async fn alice_server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    srv
}

#[tokio::test]
async fn metadata_matches_discovery_and_names_the_endpoints() {
    let srv = start().await;
    let c = reqwest::Client::new();
    let d: Value = c
        .get(format!("{}/.well-known/parla", srv.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let issuer = d["auth"]["issuer"].as_str().unwrap().to_owned();
    assert_eq!(issuer, srv.base);
    let m: Value = c
        .get(format!("{issuer}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m["issuer"], issuer);
    assert_eq!(
        m["authorization_endpoint"],
        format!("{issuer}/oauth/authorize")
    );
    assert_eq!(m["token_endpoint"], format!("{issuer}/oauth/token"));
    assert_eq!(m["revocation_endpoint"], format!("{issuer}/oauth/revoke"));
    assert_eq!(
        m["code_challenge_methods_supported"],
        serde_json::json!(["S256"])
    );
    assert_eq!(m["authorization_response_iss_parameter_supported"], true);
    assert_eq!(m["response_types_supported"], serde_json::json!(["code"]));
}

#[tokio::test]
async fn metadata_follows_rfc_8414_with_a_path_prefix() {
    let srv = TestServer::start_with(common::http::Opts {
        prefix: "/parla".into(),
        tweak: Box::new(fast),
    })
    .await;
    let origin = srv.base.strip_suffix("/parla").unwrap().to_owned();
    let c = reqwest::Client::new();
    let r = c
        .get(format!(
            "{origin}/.well-known/oauth-authorization-server/parla"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let m: Value = r.json().await.unwrap();
    assert_eq!(m["issuer"], srv.base);
    assert_eq!(m["token_endpoint"], format!("{}/oauth/token", srv.base));
}

#[tokio::test]
async fn full_flow_gives_working_tokens() {
    let srv = alice_server().await;
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    assert_eq!(q["state"], req.state);
    assert_eq!(q["iss"], srv.base);
    let r = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.headers["cache-control"], "no-store");
    let v = r.json();
    assert_eq!(v["token_type"], "Bearer");
    assert_eq!(v["expires_in"], 3600);
    assert_eq!(v["scope"], "chat admin");
    assert!(v["device_id"].as_str().unwrap().starts_with("dev_"));
    let s = Signed::from(&r);
    let c = s.client(&srv).await;
    assert_eq!(c.user_id, s.user_id);
    assert_eq!(
        c.get("/v1/session").await.expect(200).json()["device_id"],
        s.device_id
    );
}

#[tokio::test]
async fn member_does_not_get_the_admin_scope() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let s = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    assert_eq!(s.scope, "chat");
}

#[tokio::test]
async fn wrong_verifier_is_refused_and_spends_the_code() {
    let srv = alice_server().await;
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let bad = pkce();
    let r = exchange(&srv, &q["code"], &bad.verifier, &req.redirect).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
    // The right verifier no longer works: the code is spent.
    let r = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(r.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn code_replay_revokes_what_the_first_use_issued() {
    let srv = alice_server().await;
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let first = Signed::from(&exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await);
    let c = first.raw(&srv);
    c.get("/v1/session").await.expect(200);
    let again = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(again.status, 400);
    assert_eq!(again.json()["error"], "invalid_grant");
    c.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    // The refresh token of the first use is dead too.
    let r = refresh(&srv, &first.refresh).await;
    assert_eq!(r.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn redirect_mismatch_at_the_token_endpoint_is_refused() {
    let srv = alice_server().await;
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let r = exchange(
        &srv,
        &q["code"],
        &req.pkce.verifier,
        "http://127.0.0.1:43999/callback",
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn code_lives_sixty_seconds() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    srv.advance(&clk, 61);
    let r = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    // Within the minute it works.
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    srv.advance(&clk, 59);
    let r = exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn unacceptable_redirects_get_an_error_page_and_no_redirect() {
    let srv = alice_server().await;
    for bad in [
        "https://evil.example/cb",
        "http://localhost:4000/cb",
        "http://127.0.0.1.evil.example/cb",
        "http://127.0.0.1:99999/cb",
        "http://127.0.0.1:4000",
        "http://user@127.0.0.1:4000/cb",
        "parla://other/callback",
        "http://[::1]:4000/cb",
        "javascript:alert(1)",
    ] {
        let mut req = auth_req();
        req.redirect = bad.into();
        let mut b = Browser::new(&srv);
        let p = b.get(&authorize_path(&req)).await;
        assert_eq!(p.status, 400, "{bad}");
        assert!(p.headers.get("location").is_none(), "{bad}");
    }
    // The registered private-use scheme and any loopback port are fine.
    for good in [
        "parla://auth/callback",
        "http://127.0.0.1:1/cb",
        "http://127.0.0.1:65535/a/b?x=1",
    ] {
        let mut req = auth_req();
        req.redirect = good.into();
        let p = Browser::new(&srv).get(&authorize_path(&req)).await;
        assert_eq!(p.status, 200, "{good}");
    }
    // Unknown client.
    let path = authorize_path(&auth_req()).replace("parla-desktop", "other-app");
    assert_eq!(Browser::new(&srv).get(&path).await.status, 400);
}

#[tokio::test]
async fn missing_state_pkce_or_response_type_redirect_with_an_error() {
    let srv = alice_server().await;
    let base = authorize_path(&auth_req());
    let cases = [
        (strip(&base, "state"), "invalid_request"),
        (strip(&base, "code_challenge"), "invalid_request"),
        (base.replace("S256", "plain"), "invalid_request"),
        (strip(&base, "code_challenge_method"), "invalid_request"),
        (
            base.replace("response_type=code", "response_type=token"),
            "unsupported_response_type",
        ),
        (base.replace("chat+admin", "chat+nuclear"), "invalid_scope"),
    ];
    for (path, err) in cases {
        let p = Browser::new(&srv).get(&path).await;
        assert_eq!(p.status, 302, "{path}: {}", p.body);
        let loc = p.location();
        assert!(loc.starts_with(REDIRECT), "{loc}");
        let q = query_of(&loc);
        assert_eq!(q["error"], err, "{path}");
        assert_eq!(q["iss"], srv.base);
        assert!(!q.contains_key("code"));
    }
}

fn strip(path: &str, key: &str) -> String {
    let (head, q) = path.split_once('?').unwrap();
    let kept: Vec<&str> = q
        .split('&')
        .filter(|p| !p.starts_with(&format!("{key}=")))
        .collect();
    format!("{head}?{}", kept.join("&"))
}

#[tokio::test]
async fn deny_redirects_with_access_denied_and_state() {
    let srv = alice_server().await;
    let req = auth_req();
    let mut b = Browser::new(&srv);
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
    let p = b.follow(&p.location()).await;
    assert!(p.body.contains("alice") || p.body.contains("Alice"));
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "deny")],
        )
        .await;
    let q = query_of(&p.location());
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], req.state);
    assert_eq!(q["iss"], srv.base);
}

#[tokio::test]
async fn refresh_rotates_and_reuse_revokes_the_family() {
    let srv = alice_server().await;
    let s1 = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let r = refresh(&srv, &s1.refresh).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.headers["cache-control"], "no-store");
    let s2 = Signed::from(&r);
    assert_ne!(s2.refresh, s1.refresh);
    assert_ne!(s2.access, s1.access);
    assert_eq!(s2.device_id, s1.device_id);
    s2.raw(&srv).get("/v1/session").await.expect(200);
    // The old access token is replaced.
    s1.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    // A second rotation is fine.
    let s3 = Signed::from(&refresh(&srv, &s2.refresh).await);
    // Replaying the first refresh token revokes the whole family.
    let r = refresh(&srv, &s1.refresh).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
    s3.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(
        refresh(&srv, &s3.refresh).await.json()["error"],
        "invalid_grant"
    );
}

#[tokio::test]
async fn reuse_closes_the_open_socket_of_the_family() {
    let srv = alice_server().await;
    let s1 = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let s2 = Signed::from(&refresh(&srv, &s1.refresh).await);
    let c = s2.client(&srv).await;
    let mut ws = c.live().await;
    let r = refresh(&srv, &s1.refresh).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    assert_eq!(ws.close_code().await, Some(4003));
}

#[tokio::test]
async fn access_tokens_expire_and_refresh_still_works() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    srv.advance(&clk, 3599);
    s.raw(&srv).get("/v1/session").await.expect(200);
    srv.advance(&clk, 2);
    s.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenExpired);
    let s2 = Signed::from(&refresh(&srv, &s.refresh).await);
    s2.raw(&srv).get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn refresh_tokens_expire() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| c.auth.refresh_ttl_s = 3600).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    srv.advance(&clk, 3601);
    assert_eq!(
        refresh(&srv, &s.refresh).await.json()["error"],
        "invalid_grant"
    );
}

#[tokio::test]
async fn token_endpoint_errors_follow_rfc_6749() {
    let srv = alice_server().await;
    let r = form_post(&srv, "/oauth/token", &[("grant_type", "password")]).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "unsupported_grant_type");
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = form_post(
        &srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "nope"),
            ("code", "x"),
            ("code_verifier", "y"),
        ],
    )
    .await;
    assert_eq!(r.json()["error"], "invalid_client");
    let r = form_post(
        &srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "parla-desktop"),
        ],
    )
    .await;
    assert_eq!(r.json()["error"], "invalid_request");
    let r = refresh(&srv, "no-such-token").await;
    assert_eq!(r.json()["error"], "invalid_grant");
    assert!(r.json()["error_description"].is_string());
}

#[tokio::test]
async fn revocation_signs_the_device_out_at_once() {
    let srv = alice_server().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = s.client(&srv).await;
    let mut ws = c.live().await;
    let r = form_post(&srv, "/oauth/revoke", &[("token", &s.refresh)]).await;
    assert_eq!(r.status, 200);
    c.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(ws.close_code().await, Some(4003));
    assert_eq!(
        refresh(&srv, &s.refresh).await.json()["error"],
        "invalid_grant"
    );
    // Unknown tokens still answer 200 (RFC 7009).
    let r = form_post(&srv, "/oauth/revoke", &[("token", "whatever")]).await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn revoking_an_access_token_works_too() {
    let srv = alice_server().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    form_post(&srv, "/oauth/revoke", &[("token", &s.access)]).await;
    s.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn tokens_are_stored_only_as_hashes() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = alice_server().await;
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let s = Signed::from(&exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await);
    let db = std::fs::read(srv.dir.path().join("org.db")).unwrap();
    let wal = std::fs::read(srv.dir.path().join("org.db-wal")).unwrap_or_default();
    for secret in [&s.access, &s.refresh, &q["code"], &req.pkce.verifier] {
        for blob in [&db, &wal] {
            assert!(
                !blob.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "a secret is in the database file"
            );
        }
    }
}

#[tokio::test]
async fn dev_tokens_coexist_when_configured_and_are_refused_otherwise() {
    let srv = alice_server().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    s.raw(&srv).get("/v1/session").await.expect(200);
    Client::raw(&srv.base, "tok-alice")
        .get("/v1/session")
        .await
        .expect(200);
    let d: Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d["auth"]["dev_tokens"], true);
    assert_eq!(
        d["auth"]["methods"],
        serde_json::json!(["password", "token", "passkey"])
    );

    // No dev tokens configured: the same strings mean nothing.
    let srv = start_empty(|_| {}).await;
    Client::raw(&srv.base, "tok-alice")
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    let d: Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // `false` is the default and may be left out.
    assert_ne!(d["auth"]["dev_tokens"], true);
    assert_eq!(
        d["auth"]["methods"],
        serde_json::json!(["password", "passkey"])
    );
}

#[tokio::test]
async fn the_client_cannot_use_the_session_cookie_as_a_token() {
    let srv = alice_server().await;
    let mut b = Browser::new(&srv);
    b.get(&authorize_path(&auth_req())).await;
    let cookie = b.cookie.clone().unwrap();
    Client::raw(&srv.base, &cookie)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    let _ = SEC;
}
