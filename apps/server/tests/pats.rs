//! Personal access tokens (protocol 5.5): scopes, lifetimes and who may mint
//! them.

use crate::common;

use common::DAY;
use common::accounts::PW;
use common::adm::{pat_client, uid};
use common::apps::ex;
use common::auth::{clock, give_password, sign_in, start, start_clocked};
use common::convs_people::SEC;
use common::http::Client;
use parla_protocol::ErrorCode;
use parla_server::store::sql;
use serde_json::{Value, json};

#[tokio::test]
async fn a_token_is_shown_once_and_listed_without_its_secret() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let r = a
        .post_json(
            "/v1/me/tokens",
            &json!({ "name": "ci", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600 }),
        )
        .await;
    r.expect(201);
    let created = r.json();
    let token = created["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("parla_pat_"));
    assert!(token.len() > 40);
    assert_eq!(created["prefix"].as_str().unwrap(), &token[..14]);
    assert_eq!(
        created["scopes"],
        ex(&crate::common::sc::of(&[crate::common::sc::READS]))
    );
    assert!(created["expires"].as_u64().is_some());
    assert!(created["last_used"].is_null());

    let list = a.get("/v1/me/tokens").await;
    list.expect(200);
    let body = String::from_utf8(list.body.clone()).unwrap();
    assert!(!body.contains(&token), "the secret is never listed");
    assert!(!body.contains("\"token\""));
    let items = list.json()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "ci");
    assert_eq!(items[0]["prefix"], created["prefix"]);
    // Only the hash is stored.
    let st = srv.storage();
    let hash = parla_server::auth::tokens::sha256_hex(&token);
    assert!(
        parla_server::store::sql(&*st)
            .pat_info(&hash)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_read_token_cannot_write_and_the_error_names_the_scope() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (r, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let g = r.conversation("general").await;
    r.get(&r.wpath(&format!("/conversations/{}/messages", g.id)))
        .await
        .expect(200);
    let e = r
        .post_resp(&g.id, &json!({ "text": "no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "chat_write");
    r.post_json(
        &r.wpath("/conversations"),
        &json!({"kind": "channel", "name": "x"}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // Nothing was posted.
    assert!(
        a.history(&g.id, "")
            .await
            .messages
            .iter()
            .all(|m| m.text != "no")
    );
}

#[tokio::test]
async fn write_files_and_admin_scopes_are_separate() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;

    let (w, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let m = w.post(&g.id, "from a write token").await;
    assert_eq!(m.text, "from a write token");
    let e = w
        .create_file_resp("a.txt", "text/plain", 3, None)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "files_write");
    let e = w
        .get(&w.wpath("/admin/members"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "admin");
    let e = w
        .patch_settings(&json!({ "description": "x" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "admin");

    let (f, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::FILES]),
    )
    .await;
    f.create_file_resp("a.txt", "text/plain", 3, None)
        .await
        .expect(201);
    let e = f
        .post_resp(&g.id, &json!({ "text": "no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "chat_write");
    // Writing and uploading imply reading.
    f.get(&f.wpath("/bootstrap")).await.expect(200);
}

#[tokio::test]
async fn admin_tokens_need_an_admin_and_the_organisation_policy() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let e = b
        .make_pat(&["admin"])
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["scope"], "admin");
    // An admin still needs the organisation to allow it.
    let e = a
        .make_pat(&["admin"])
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "allow_admin_tokens");
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (t, body) = pat_client(&srv, &a, &["admin"]).await;
    assert_eq!(
        body["scopes"],
        ex(&crate::common::sc::of(&[
            crate::common::sc::READS,
            &["admin"]
        ]))
    );
    t.get(&t.wpath("/admin/members")).await.expect(200);
    // The role still limits an admin token: it is only as strong as its user.
    let (tb, _) = {
        let r = b
            .make_pat(&crate::common::sc::of(&[
                crate::common::sc::READS,
                crate::common::sc::WRITES,
            ]))
            .await;
        r.expect(201);
        let tok = r.json()["token"].as_str().unwrap().to_owned();
        (Client::new(&srv.base, &tok).await, ())
    };
    tb.get(&tb.wpath("/admin/members"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn bad_requests_and_a_token_cannot_make_tokens() {
    let srv = start().await;
    let a = srv.client("alice").await;
    for body in [
        json!({ "name": "x", "scopes": [] }),
        json!({ "name": "x", "scopes": ["root"] }),
        json!({ "name": "  ", "scopes": crate::common::sc::of(&[crate::common::sc::READS]) }),
        json!({ "name": "x", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 5 }),
    ] {
        a.post_json("/v1/me/tokens", &body)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // The coarse names of earlier drafts are not scopes.
    for old in ["read", "write", "files", "chat"] {
        a.post_json("/v1/me/tokens", &json!({ "name": "x", "scopes": [old] }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let (t, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    t.make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.delete("/v1/me/tokens/pat_x")
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn expiry_uses_the_clock() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let r = a
        .post_json(
            "/v1/me/tokens",
            &json!({ "name": "short", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600 }),
        )
        .await;
    r.expect(201);
    let tok = r.json()["token"].as_str().unwrap().to_owned();
    let t = Client::new(&srv.base, &tok).await;
    srv.advance(&c, 3599);
    t.get("/v1/session").await.expect(200);
    srv.advance(&c, 2);
    t.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenExpired);
}

#[tokio::test]
async fn revoking_stops_the_token_and_closes_its_socket() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (t, created) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();
    let mut ev = t.live().await;
    // Another user's token is not found.
    b.delete(&format!("/v1/me/tokens/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.delete(&format!("/v1/me/tokens/{id}")).await.expect(204);
    assert_eq!(ev.close_code().await, Some(4003));
    t.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert!(
        a.get("/v1/me/tokens").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    a.delete(&format!("/v1/me/tokens/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn last_used_is_written_at_most_once_an_hour() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let (t, created) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let first = created["created"].as_u64().unwrap();
    let last = |a: &Client| {
        let a = a.clone();
        async move { a.get("/v1/me/tokens").await.json()["items"][0]["last_used"].clone() }
    };
    // `pat_client` already used the token once (the session call).
    assert_eq!(last(&a).await, json!(first));
    srv.advance(&c, 120);
    t.get("/v1/session").await.expect(200);
    t.get("/v1/session").await.expect(200);
    assert_eq!(last(&a).await, json!(first), "no write within the hour");
    srv.advance(&c, 3600);
    t.get("/v1/session").await.expect(200);
    assert_eq!(last(&a).await, json!(first + 3720 * SEC));
}

#[tokio::test]
async fn a_deactivated_user_loses_their_tokens() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (t, _) = pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    a.patch_member(&uid(&srv, "bob"), &json!({ "deactivated": true }))
        .await
        .expect(200);
    t.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn a_write_token_does_not_reach_admin_only_actions() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let c = srv.client("carol").await;
    let ch = c
        .post_json(
            &c.wpath("/conversations"),
            &json!({ "kind": "channel", "name": "carols" }),
        )
        .await
        .expect(201)
        .json();
    let ch = ch["id"].as_str().unwrap().to_owned();
    let (w, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    // Delete, groups and webhooks are admin actions.
    w.delete(&w.wpath(&format!("/conversations/{ch}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    w.post_json(&w.wpath("/groups"), &json!({ "name": "G" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    w.post_json(
        &w.wpath("/webhooks"),
        &json!({ "name": "hook", "conversation": ch }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // Patching a channel alice is not in succeeds only through her admin role.
    w.patch_json(
        &w.wpath(&format!("/conversations/{ch}")),
        &json!({ "topic": "x" }),
    )
    .await
    .expect_error(403, ErrorCode::NotMember);
    // The same token with the admin scope may.
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (adm, _) = pat_client(&srv, &a, &["admin"]).await;
    adm.patch_json(
        &adm.wpath(&format!("/conversations/{ch}")),
        &json!({ "topic": "x" }),
    )
    .await
    .expect(200);
    // And a write token still edits a channel its holder belongs to.
    let (cw, _) = pat_client(
        &srv,
        &c,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    cw.patch_json(
        &cw.wpath(&format!("/conversations/{ch}")),
        &json!({ "topic": "y" }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn with_a_session_lifetime_a_token_needs_an_expiry_within_it_and_a_fresh_password() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    give_password(&srv, "bob", PW);
    a.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 2 }))
        .await
        .expect(200);
    let s = sign_in(&srv, "bob", PW).await;
    let b = s.raw(&srv);
    let mint = |body: Value| {
        let b = b.clone();
        async move { b.post_json("/v1/me/tokens", &body).await }
    };
    // No expiry at all, or one beyond the lifetime: refused.
    mint(json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "password": PW }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    mint(json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 30 * DAY, "password": PW }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Within the lifetime but without the password: refused.
    let r = mint(json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600 })).await;
    assert!(matches!(r.status, 400 | 403), "{}", r.status);
    let r = mint(json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600, "password": "wrong wrong wrong" })).await;
    assert_eq!(r.status, 403);
    // With both: minted, and it expires with the session's window.
    mint(json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600, "password": PW }))
        .await
        .expect(201);
}

#[tokio::test]
async fn without_a_session_lifetime_tokens_are_minted_as_before() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
        .await
        .expect(201);
}

#[tokio::test]
async fn a_passwordless_account_can_mint_a_token_after_a_recent_sign_in() {
    const PW: &str = "correct horse battery";
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 2 }))
        .await
        .expect(200);
    give_password(&srv, "bob", PW);
    let s = sign_in(&srv, "bob", PW).await;
    let b = s.raw(&srv);
    // From now on the account signs in without a password (by email code or
    // passkey): it has neither a password nor an authenticator.
    let bob = srv.client("bob").await.user_id;
    sql(&*srv.storage())
        .delete_credentials(&bob, "password")
        .unwrap();
    let body = json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600 });
    // Just signed in: that is the proof.
    b.post_json("/v1/me/tokens", &body).await.expect(201);
    // Eleven minutes later the sign-in is no longer recent: sign in again.
    srv.advance(&clk, 660);
    b.post_json("/v1/me/tokens", &body)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A password given anyway is not a way round it.
    b.post_json(
        "/v1/me/tokens",
        &json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS]), "expires_in_s": 3600, "password": PW }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
}
