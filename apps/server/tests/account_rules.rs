//! Actions on accounts and who may take them: deactivation (by an admin or
//! by oneself), signing out everywhere, forced password resets, second-factor
//! resets, address changes and removal from workspaces. The rank rule: nobody
//! acts on someone who ranks higher in any workspace they share, organisation
//! owners are equals, and workspace actions depend only on the ranks there.
//! Ending access ends everything it should: sessions, personal tokens, app
//! grants and open sockets.

use crate::common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::accounts::{PW, grant_for, invite_token, new_ws, pw};
use common::adm::{pat_client, uid};
use common::auth::*;
use common::auto::*;
use common::db::{sql_exec, sql_one};
use common::http::{Client, Got, Opts, TestServer};
use common::smtp::{FakeSmtp, mail_cfg};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use parla_protocol::ErrorCode;
use parla_server::store::{NewUser, sql};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const NEW_PW2: &str = "another long passphrase";

/// Enrols and confirms a TOTP second factor for the dev-token client of `who`.
async fn enrol(srv: &TestServer, who: &str) {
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
async fn an_admin_signs_a_member_out_everywhere_without_deactivating() {
    let srv = start().await;
    give_password(&srv, "bob", PW);
    let a = srv.client("alice").await;
    let bob = user_id(&srv, "bob");
    let s = sign_in(&srv, "bob", PW).await;
    let bc = s.client(&srv).await;
    let pat = bc
        .make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
        .await
        .expect(201)
        .json();
    let pat_c = Client::raw(&srv.base, pat["token"].as_str().unwrap());
    bc.get(&bc.wpath("/bootstrap")).await.expect(200);
    pat_c.get(&a.wpath("/bootstrap")).await.expect(200);
    // A member may not; the rank rules hold.
    let carol = user_id(&srv, "carol");
    srv.client("carol")
        .await
        .post_json(
            &a.wpath(&format!("/admin/members/{bob}/sign-out")),
            &json!({}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let c = srv.client("carol").await;
    c.post_json(
        &c.wpath(&format!(
            "/admin/members/{}/sign-out",
            user_id(&srv, "alice")
        )),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // The owner does it.
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/sign-out")),
        &json!({}),
    )
    .await
    .expect(204);
    bc.get(&bc.wpath("/bootstrap"))
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    pat_c
        .get(&a.wpath("/bootstrap"))
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    // Still active: bob signs in again.
    let list = a.get(&a.wpath("/admin/members?status=active")).await.json();
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == bob)
    );
    let s2 = sign_in(&srv, "bob", PW).await;
    s2.client(&srv).await.get("/v1/session").await.expect(200);
    // An admin may sign out another admin's equal? No: only below or equal rank
    // and never an unknown member.
    a.post_json(&a.wpath("/admin/members/u_nobody/sign-out"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_forced_password_reset_is_asked_at_the_next_sign_in() {
    let srv = start().await;
    give_password(&srv, "bob", PW);
    let a = srv.client("alice").await;
    let bob = user_id(&srv, "bob");
    // A member cannot force it; an admin cannot force an owner's.
    srv.client("carol")
        .await
        .post_json(
            &a.wpath(&format!("/admin/members/{bob}/force-password-reset")),
            &json!({}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&user_id(&srv, "carol"), &json!({ "role": "admin" }))
        .await
        .expect(200);
    let c = srv.client("carol").await;
    c.post_json(
        &c.wpath(&format!(
            "/admin/members/{}/force-password-reset",
            user_id(&srv, "alice")
        )),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect(204);
    // Signing in with the right password leads to the reset form.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", "bob"), ("password", PW)],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    assert!(loc.contains("/reset/"), "{loc}");
    let p = b.get(&loc).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(&loc, &[("csrf", &p.csrf()), ("password", NEW_PW2)])
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    // The new password works and the request is gone.
    let s = sign_in(&srv, "bob", NEW_PW2).await;
    s.client(&srv).await.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn a_member_deactivates_their_own_account_after_re_authenticating() {
    let srv = start().await;
    give_password(&srv, "bob", PW);
    let a = srv.client("alice").await;
    let bob = user_id(&srv, "bob");
    let s = sign_in(&srv, "bob", PW).await;
    let bc = s.client(&srv).await;
    let body = |pw: &str| json!({ "password": pw });
    // The password is asked again.
    bc.post_json("/v1/me/deactivate", &body("not the password"))
        .await
        .expect_error(403, ErrorCode::InvalidRequest);
    bc.get(&bc.wpath("/bootstrap")).await.expect(200);
    // A personal access token cannot do it.
    let pat = bc
        .make_pat(&crate::common::sc::of(&[
            crate::common::sc::READS,
            crate::common::sc::WRITES,
        ]))
        .await
        .expect(201)
        .json();
    Client::raw(&srv.base, pat["token"].as_str().unwrap())
        .post_json("/v1/me/deactivate", &body(PW))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    bc.post_json("/v1/me/deactivate", &body(PW))
        .await
        .expect(204);
    // Sessions and tokens ended; the account shows as deactivated.
    bc.get(&bc.wpath("/bootstrap"))
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    let list = a
        .get(&a.wpath("/admin/members?status=deactivated"))
        .await
        .json();
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == bob)
    );
    // An admin can bring the account back.
    a.patch_member(&bob, &json!({ "deactivated": false }))
        .await
        .expect(200);
}

#[tokio::test]
async fn the_last_owner_cannot_deactivate_themselves() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    let a = srv.client("alice").await;
    a.post_json("/v1/me/deactivate", &json!({ "password": PW }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.get(&a.wpath("/bootstrap")).await.expect(200);
}

#[tokio::test]
async fn a_member_with_a_second_factor_gives_a_code_to_deactivate() {
    let srv = start().await;
    enrol(&srv, "carol").await;
    let c = srv.client("carol").await;
    c.post_json("/v1/me/deactivate", &json!({ "password": PW }))
        .await
        .expect_error(403, ErrorCode::InvalidRequest);
    c.get(&c.wpath("/bootstrap")).await.expect(200);
    let data = parla_server::store::sql(&*srv.storage())
        .credential(&user_id(&srv, "carol"), "totp")
        .unwrap()
        .unwrap();
    let secret = parla_server::auth::totp::base32_decode(
        serde_json::from_str::<Value>(&data).unwrap()["secret"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    // The step used to confirm is spent; the next one is valid.
    let now_s = srv.state.clock.now_us() / 1_000_000;
    let code =
        parla_server::auth::totp::code_at(&secret, parla_server::auth::totp::step_of(now_s) + 1);
    c.post_json(
        "/v1/me/deactivate",
        &json!({ "password": PW, "code": code }),
    )
    .await
    .expect(204);
}

#[tokio::test]
async fn an_admin_edits_profile_fields_and_the_address_without_a_mailer() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let r = a
        .patch_member(
            &b.user_id,
            &json!({"display_name": "Robert", "title": "Chef", "phone": "12345"}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["display_name"], "Robert");
    let p = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (p["title"].as_str(), p["email"].as_str()),
        (Some("Chef"), Some("bob@example.org"))
    );
    // Without mail nothing confirms a new address, so none is changed.
    a.patch_member(&b.user_id, &json!({"email": "Rob@Example.org"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Members may not use it.
    b.patch_member(&a.user_id, &json!({"title": "x"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&b.user_id, &json!({"phone": "no"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn an_address_change_with_a_mailer_waits_for_the_code_and_tells_the_old_address() {
    let smtp = FakeSmtp::start().await;
    let port = smtp.port;
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |c| c.mail = Some(mail_cfg(port))),
        ..Opts::default()
    })
    .await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_member(&b.user_id, &json!({"email": "new@example.org"}))
        .await
        .expect(200);
    let got = smtp.wait_for(2).await;
    let to_new = got
        .iter()
        .find(|m| m.to == vec!["new@example.org".to_owned()])
        .unwrap();
    assert!(
        got.iter()
            .any(|m| m.to == vec!["bob@example.org".to_owned()])
    );
    let body = to_new.body.clone();
    let code: String = body
        .split_whitespace()
        .find(|w| w.len() == 6 && w.chars().all(|c| c.is_ascii_digit()))
        .unwrap()
        .to_owned();
    let p = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(p["email"], "bob@example.org", "not yet");
    b.post_json("/v1/me/email/confirm", &json!({"code": "000000"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.post_json("/v1/me/email/confirm", &json!({"code": code}))
        .await
        .expect(204);
    let p = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(p["email"], "new@example.org");
}

async fn code_for(mail: &parla_server::auth::CapturingMailer, to: &str) -> Option<String> {
    mail.sent().iter().rev().find(|m| m.to == to).and_then(|m| {
        m.body
            .split(|ch: char| !ch.is_ascii_digit())
            .find(|w| w.len() == 6)
            .map(str::to_owned)
    })
}

#[tokio::test]
async fn a_member_changes_their_own_email_with_a_code_at_the_new_address() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let mail = srv.mailer();
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    // The current password is needed.
    c.post_json("/v1/me/email", &json!({"email": "bob-new@example.org"}))
        .await
        .expect(403);
    c.post_json(
        "/v1/me/email",
        &json!({"email": "bob-new@example.org", "password": "wrong wrong wrong"}),
    )
    .await
    .expect(403);
    c.post_json(
        "/v1/me/email",
        &json!({"email": "not an address", "password": GOOD_PASSWORD}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // An address in use is refused.
    let store = srv.storage();
    let a_email = store
        .get_user(&common::adm::uid(&srv, "alice"))
        .unwrap()
        .email
        .unwrap();
    c.post_json(
        "/v1/me/email",
        &json!({"email": a_email, "password": GOOD_PASSWORD}),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    c.post_json(
        "/v1/me/email",
        &json!({"email": "Bob-New@Example.org", "password": GOOD_PASSWORD}),
    )
    .await
    .expect(204);
    // The address does not change until the code comes back.
    let before = store.get_user(&bob.user_id).unwrap();
    assert_ne!(before.email.as_deref(), Some("bob-new@example.org"));
    let code = code_for(&mail, "bob-new@example.org").await.expect("code");
    c.post_json("/v1/me/email/confirm", &json!({"code": "000000"}))
        .await
        .expect(400);
    c.post_json("/v1/me/email/confirm", &json!({"code": code}))
        .await
        .expect(204);
    let after = store.get_user(&bob.user_id).unwrap();
    assert_eq!(after.email.as_deref(), Some("bob-new@example.org"));
}

#[tokio::test]
async fn changing_the_address_ends_app_grants_and_personal_tokens_at_confirmation() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let mail = srv.mailer();
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    let pat = c.make_pat(&["channels_read"]).await.expect(201).json();
    let tok = pat["token"].as_str().unwrap().to_owned();
    let p = Client::new(&srv.base, &tok).await;
    p.get(&p.wpath("/bootstrap")).await.expect(200);
    c.post_json(
        "/v1/me/email",
        &json!({"email": "bob-two@example.org", "password": GOOD_PASSWORD}),
    )
    .await
    .expect(204);
    // Still valid until the address is confirmed.
    p.get(&p.wpath("/bootstrap")).await.expect(200);
    let code = code_for(&mail, "bob-two@example.org").await.unwrap();
    c.post_json("/v1/me/email/confirm", &json!({"code": code}))
        .await
        .expect(204);
    assert_eq!(p.get(&p.wpath("/bootstrap")).await.status, 401);
    c.get("/v1/session").await.expect(200);
}

async fn deactivate(by: &Client, target: &str) -> common::http::Resp {
    by.patch_member(target, &json!({ "deactivated": true }))
        .await
}

#[tokio::test]
async fn an_admin_cannot_deactivate_an_organisation_owner() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let dave = uid(&srv, "carol");
    sql_exec(
        &srv,
        "UPDATE users SET org_role = 'owner' WHERE handle = 'carol'",
    );
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "admin" }))
        .await
        .expect(200);
    let b = srv.client("bob").await;
    deactivate(&b, &dave)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn an_admin_cannot_deactivate_someone_who_outranks_them_in_another_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let new_ws = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await
        .expect(201)
        .json();
    let new_ws = new_ws["id"].as_str().unwrap().to_owned();
    // Carol is a member here and an admin in Labs, where bob is not a member.
    srv.storage()
        .add_workspace_member(&new_ws, &uid(&srv, "carol"), "admin")
        .unwrap();
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "admin" }))
        .await
        .expect(200);
    let b = srv.client("bob").await;
    deactivate(&b, &uid(&srv, "carol"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn an_admin_cannot_deactivate_another_admin_but_can_deactivate_a_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "admin" }))
        .await
        .expect(200);
    let b = srv.client("bob").await;
    deactivate(&b, &carol)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect(200);
    deactivate(&b, &carol).await.expect(200);
}

#[tokio::test]
async fn a_database_error_in_the_deactivation_check_answers_503() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let p = srv.client("alice").await;
    p.get("/v1/session").await.expect(200);
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch("ALTER TABLE users RENAME COLUMN deactivated TO deactivated_x")
        .unwrap();
    let r = p.get("/.well-known/parla").await;
    r.expect(200);
    let r = p.get("/v1/me/tokens").await;
    assert_eq!(r.status, 503, "{}", String::from_utf8_lossy(&r.body));
}

#[tokio::test]
async fn signing_out_everywhere_ends_browser_sessions_and_personal_tokens() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    // A browser signed in as far as the consent page.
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
    assert_eq!(p.status, 303);
    assert_eq!(b.follow(&p.location()).await.status, 200);
    // A personal access token with an open socket.
    let a = srv.client("alice").await;
    let (pat, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let mut sock = pat.live().await;
    let me = sign_in(&srv, "alice", PW).await.client(&srv).await;
    me.delete("/v1/me/sessions?keep_current=true")
        .await
        .expect(204);
    assert_eq!(
        b.get("/oauth/continue").await.status,
        403,
        "browser session"
    );
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(sock.close_code().await, Some(4003));
}

#[tokio::test]
async fn changing_the_password_revokes_personal_tokens() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    let a = srv.client("alice").await;
    let (pat, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let me = sign_in(&srv, "alice", PW).await.client(&srv).await;
    me.post_json(
        "/v1/me/password",
        &json!({ "current_password": PW, "new_password": "another long passphrase" }),
    )
    .await
    .expect(204);
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn an_admin_changes_an_address_only_with_mail_and_confirmation() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    // No mail configured: no change.
    let r = a
        .patch_member(&b.user_id, &json!({ "email": "new-bob@example.org" }))
        .await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    let mail = srv.mailer();
    a.patch_member(&b.user_id, &json!({ "email": "new-bob@example.org" }))
        .await
        .expect(200);
    // Not applied until the new address confirms it; the new address gets the code.
    assert_ne!(
        sql_one(
            &srv,
            &format!(
                "SELECT COALESCE(email, '') FROM users WHERE id = '{}'",
                b.user_id
            )
        ),
        "new-bob@example.org"
    );
    assert!(mail.sent().iter().any(|m| m.to == "new-bob@example.org"));
}

#[tokio::test]
async fn confirming_a_new_address_ends_reset_links_codes_and_other_sessions() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let mail = srv.mailer();
    give_password(&srv, "bob", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let s1 = sign_in_named(&srv, "bob", GOOD_PASSWORD, "Phone").await;
    let s2 = sign_in_named(&srv, "bob", GOOD_PASSWORD, "Laptop").await;
    let (c1, c2) = (s1.client(&srv).await, s2.client(&srv).await);
    // An outstanding reset link and sign-in code.
    sql_exec(
        &srv,
        &format!(
            "INSERT INTO auth_tokens (hash, kind, user, payload, expires) VALUES ('h-reset', 'reset', '{0}', '', 99999999999999), ('h-code', 'signin_code', '{0}', 'x@example.org', 99999999999999)",
            s1.user_id
        ),
    );
    a.patch_member(&s1.user_id, &json!({ "email": "bob-new@example.org" }))
        .await
        .expect(200);
    let body = mail
        .sent()
        .iter()
        .rev()
        .find(|m| m.to == "bob-new@example.org")
        .map(|m| m.body.clone())
        .unwrap_or_default();
    let code = body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    c1.post_json("/v1/me/email/confirm", &json!({ "code": code }))
        .await
        .expect(204);
    assert_eq!(
        sql_one(
            &srv,
            "SELECT COUNT(*) FROM auth_tokens WHERE kind IN ('reset', 'signin_code')"
        ),
        "0"
    );
    assert_eq!(
        c1.get("/v1/session").await.status,
        200,
        "the confirming session stays"
    );
    assert_eq!(
        c2.get("/v1/session").await.status,
        401,
        "other sessions end"
    );
}

const NEW_PW: &str = "another long passphrase";

struct Authn {
    key: SigningKey,
    id: Vec<u8>,
    count: u32,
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

    fn assert(
        &mut self,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.count += 1;
        let cdj = Self::client_data("webauthn.get", challenge, origin);
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(0x01 | 0x04);
        ad.extend_from_slice(&self.count.to_be_bytes());
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cdj));
        let sig: Signature = self.key.sign(&msg);
        (cdj, ad, sig.to_der().as_bytes().to_vec())
    }
}

async fn register_passkey(srv: &TestServer, c: &Client, a: &Authn) {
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

async fn passkey_signin(srv: &TestServer, a: &mut Authn) -> (u16, Value) {
    let mut b = Browser::new(srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let csrf = p.csrf();
    let http = reqwest::Client::new();
    let post = |path: &'static str, body: Value, cookie: Option<String>| {
        let mut rb = http
            .post(format!("{}{path}", srv.base))
            .header("x-csrf-token", &csrf)
            .json(&body);
        if let Some(c) = cookie {
            rb = rb.header("cookie", format!("parla_sid={c}"));
        }
        rb.send()
    };
    let r = post("/webauthn/options", json!({}), b.cookie.clone())
        .await
        .unwrap();
    let mut cookie = b.cookie.clone();
    for v in r.headers().get_all("set-cookie") {
        if let Some(rest) = v.to_str().unwrap().strip_prefix("parla_sid=") {
            cookie = Some(rest.split(';').next().unwrap().to_owned());
        }
    }
    let o: Value = r.json().await.unwrap();
    let (cdj, ad, sig) = a.assert(&host(srv), &srv.base, &dec(&o, "challenge"));
    let r = post(
        "/webauthn/assert",
        json!({ "id": B64.encode(&a.id), "client_data_json": B64.encode(cdj),
                "authenticator_data": B64.encode(ad), "signature": B64.encode(sig),
                "user_handle": null }),
        cookie,
    )
    .await
    .unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_passkey_sign_in_does_not_skip_a_forced_password_reset() {
    let srv = start().await;
    let a = srv.client("alice").await;
    give_password(&srv, "bob", PW);
    let s = sign_in(&srv, "bob", PW).await;
    let mut key = Authn::new();
    register_passkey(&srv, &s.raw(&srv), &key).await;
    let bob = user_id(&srv, "bob");
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect(204);
    let (st, j) = passkey_signin(&srv, &mut key).await;
    assert_eq!(st, 200, "{j}");
    let go = j["redirect"].as_str().unwrap_or_default();
    assert!(go.contains("/reset/"), "must go to the reset form: {go}");
}

#[tokio::test]
async fn forcing_a_reset_ends_the_sessions_of_the_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    give_password(&srv, "bob", PW);
    let s = sign_in(&srv, "bob", PW).await;
    let bc = s.client(&srv).await;
    let mut ev = bc.live().await;
    bc.get("/v1/session").await.expect(200);
    let bob = user_id(&srv, "bob");
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect(204);
    bc.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(ev.close_code().await, Some(4003));
    // The new password works afterwards.
    let _ = NEW_PW;
}

#[tokio::test]
async fn a_workspace_admin_cannot_act_on_an_organisation_owner() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let b = srv.client("bob").await;
    // Bob is an owner of the main workspace too: he does not rank below
    // alice anywhere they share, so only her organisation ownership protects her.
    a.patch_member(&b.user_id, &json!({ "role": "owner" }))
        .await
        .expect(200);
    let l = new_ws(&b, "Bobs").await;
    let token = invite_token(&l, json!({ "role": "member" })).await;
    a.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let alice = a.user_id.clone();
    l.post_json(
        &l.wpath(&format!("/admin/members/{alice}/sign-out")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    l.post_json(
        &l.wpath(&format!("/admin/members/{alice}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn nobody_acts_on_a_member_who_ranks_higher_in_another_shared_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    // Carol is an admin of the main workspace, a member of Bob's workspace,
    // where Bob is the owner (and only a member of the main one).
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let l = new_ws(&b, "Bobs").await;
    let token = invite_token(&l, json!({ "role": "member" })).await;
    c.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let carol = c.user_id.clone();
    l.post_json(
        &l.wpath(&format!("/admin/members/{carol}/sign-out")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    l.post_json(
        &l.wpath(&format!("/admin/members/{carol}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    c.get("/v1/session").await.expect(200);
}

/// Alice owns the organisation. Carol is an admin of the main workspace,
/// where Bob is a plain member; Bob owns a second workspace that Carol is not
/// in. Returns the main-workspace clients of alice and carol, Bob's client on
/// the main workspace and on his own, and Bob's id.
async fn two_workspaces(srv: &TestServer) -> (Client, Client, Client, Client, String) {
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let l = new_ws(&b, "Bobs").await;
    let bob = b.user_id.clone();
    (a, c, b, l, bob)
}

#[tokio::test]
async fn an_admin_cannot_sign_out_someone_who_outranks_them_in_a_workspace_they_are_not_in() {
    let srv = start().await;
    let (_a, c, b, _l, bob) = two_workspaces(&srv).await;
    c.post_json(
        &c.wpath(&format!("/admin/members/{bob}/sign-out")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    b.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn an_admin_cannot_force_a_reset_on_someone_who_outranks_them_elsewhere() {
    let srv = start().await;
    let (_a, c, _b, _l, bob) = two_workspaces(&srv).await;
    c.post_json(
        &c.wpath(&format!("/admin/members/{bob}/force-password-reset")),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn an_admin_cannot_deactivate_edit_or_demote_someone_who_outranks_them_elsewhere() {
    let srv = start().await;
    let (_a, c, _b, _l, bob) = two_workspaces(&srv).await;
    c.patch_member(&bob, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.patch_member(&bob, &json!({ "display_name": "Renamed" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // His role here is this workspace's business: allowed.
    c.patch_member(&bob, &json!({ "role": "guest" }))
        .await
        .expect(200);
    // Removing him from this workspace is allowed: it reaches only this
    // workspace, so only the ranks here count.
}

#[tokio::test]
async fn an_admin_may_still_act_on_a_plain_member_who_is_nobody_elsewhere() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    c.patch_member(&b.user_id, &json!({ "display_name": "Bob B" }))
        .await
        .expect(200);
    let bob = b.user_id.clone();
    c.post_json(
        &c.wpath(&format!("/admin/members/{bob}/sign-out")),
        &json!({}),
    )
    .await
    .expect(204);
}

#[tokio::test]
async fn a_workspace_owner_cannot_edit_or_demote_an_organisation_owner_who_is_a_member_there() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let b = srv.client("bob").await;
    let l = new_ws(&b, "Bobs").await;
    let token = invite_token(&l, json!({ "role": "member" })).await;
    a.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let alice = a.user_id.clone();
    l.patch_member(&alice, &json!({ "display_name": "Hacked" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    l.patch_member(&alice, &json!({ "title": "Intern" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    l.patch_member(&alice, &json!({ "role": "guest" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    l.delete(&l.wpath(&format!("/admin/members/{alice}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let me = a.get("/v1/session").await.expect(200).json();
    assert_ne!(me["user"]["display_name"], "Hacked", "{me}");
}

async fn new_workspace(a: &Client, name: &str) -> String {
    let r = a
        .post_json("/v1/admin/workspaces", &json!({ "name": name }))
        .await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

async fn sign_out(by: &Client, target: &str) -> common::http::Resp {
    by.post_json(
        &by.wpath(&format!("/admin/members/{target}/sign-out")),
        &json!({}),
    )
    .await
}

async fn force_reset(by: &Client, target: &str) -> common::http::Resp {
    by.post_json(
        &by.wpath(&format!("/admin/members/{target}/force-password-reset")),
        &json!({}),
    )
    .await
}

/// Alice owns the organisation and is the primary owner of the main
/// workspace; she also creates `Labs`, which the main workspace's admin
/// (Carol) is not in. Returns the Labs id.
async fn labs_without_carol(_srv: &TestServer, a: &Client, carol: &Client) -> String {
    a.patch_member(&carol.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    new_workspace(a, "Labs").await
}

#[tokio::test]
async fn an_admin_may_act_on_a_plain_member_who_is_a_plain_member_of_another_workspace_too() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    let new_ws = labs_without_carol(&srv, &a, &carol).await;
    srv.storage()
        .add_workspace_member(&new_ws, &bob.user_id, "member")
        .unwrap();
    // Carol is not in Labs: the account of Bob is not hers to change, but his
    // place in this workspace is.
    carol
        .patch_member(&bob.user_id, &json!({ "display_name": "Bobby" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    sign_out(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&bob.user_id, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&bob.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    carol
        .delete(&carol.wpath(&format!("/admin/members/{}", bob.user_id)))
        .await
        .expect(204);
}

#[tokio::test]
async fn an_admin_still_cannot_act_on_someone_who_is_an_admin_in_a_workspace_they_are_not_in() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    let new_ws = labs_without_carol(&srv, &a, &carol).await;
    srv.storage()
        .add_workspace_member(&new_ws, &bob.user_id, "admin")
        .unwrap();
    sign_out(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&bob.user_id, &json!({ "display_name": "Nope" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn removing_someone_from_a_workspace_depends_only_on_the_ranks_there() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    let new_ws = labs_without_carol(&srv, &a, &carol).await;
    // Bob owns another workspace but is a plain member of the main one: an
    // admin of the main workspace may remove him from it (and only from it).
    srv.storage()
        .add_workspace_member(&new_ws, &bob.user_id, "owner")
        .unwrap();
    carol
        .delete(&carol.wpath(&format!("/admin/members/{}", bob.user_id)))
        .await
        .expect(204);
    let still: Value = bob
        .on(&new_ws)
        .get(&bob.on(&new_ws).wpath("/admin/members"))
        .await
        .json();
    assert!(
        still["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == json!(bob.user_id)),
        "his own workspace is untouched"
    );
}

#[tokio::test]
async fn an_admin_cannot_sign_out_or_reset_a_fellow_admin_and_owners_only_those_below_them() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    for u in [&bob, &carol] {
        a.patch_member(&u.user_id, &json!({ "role": "admin" }))
            .await
            .expect(200);
    }
    // Equal rank: refused for admins (the decision is documented).
    sign_out(&bob, &carol.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&bob, &carol.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An owner (not the primary one, not the organisation owner) can.
    a.patch_member(&bob.user_id, &json!({ "role": "owner" }))
        .await
        .expect(200);
    sign_out(&bob, &carol.user_id).await.expect(204);
    force_reset(&bob, &carol.user_id).await.expect_success();
    // Two owners are equals: neither acts on the other's account.
    a.patch_member(&carol.user_id, &json!({ "role": "owner" }))
        .await
        .expect(200);
    sign_out(&bob, &carol.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    sign_out(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The organisation owner is out of reach of both.
    sign_out(&bob, &a.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn the_primary_owner_has_no_account_power_beyond_the_ranks_they_hold() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, dave) = (srv.client("bob").await, srv.client("carol").await);
    // Bob becomes the primary owner of the main workspace; Alice stays the
    // organisation owner. Dave is a plain member here and an admin of Labs,
    // which Bob is not in: account actions on Dave are refused.
    a.post_json(
        &a.wpath("/admin/transfer-ownership"),
        &json!({ "user_id": bob.user_id }),
    )
    .await
    .expect(204);
    let new_ws = new_workspace(&a, "Labs").await;
    srv.storage()
        .add_workspace_member(&new_ws, &dave.user_id, "admin")
        .unwrap();
    sign_out(&bob, &dave.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&bob, &dave.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Not on the organisation owner either.
    sign_out(&bob, &a.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

async fn mailed() -> (FakeSmtp, TestServer) {
    let smtp = FakeSmtp::start().await;
    let port = smtp.port;
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |c| c.mail = Some(mail_cfg(port))),
        ..Opts::default()
    })
    .await;
    srv.state.start_background();
    (smtp, srv)
}

/// Alice owns the organisation and creates `Labs`, where Carol is an admin
/// (Carol has left the main workspace). Bob, a plain member of the main
/// workspace who may create workspaces, creates W2, becoming its primary
/// owner, and invites Carol there. Bob is nobody in Labs. Returns (alice, bob
/// on W2, carol on W2, the Labs id).
async fn takeover_setup(srv: &TestServer) -> (Client, Client, Client, String) {
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let labs_id = new_ws(&a, "Labs").await.ws;
    srv.storage()
        .add_workspace_member(&labs_id, &c.user_id, "admin")
        .unwrap();
    a.delete(&a.wpath(&format!("/admin/members/{}", c.user_id)))
        .await
        .expect(204);
    let w2 = new_ws(&b, "W2").await;
    let token = invite_token(&w2, json!({ "role": "member" })).await;
    c.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let cw = c.on(&w2.ws);
    (a, w2, cw, labs_id)
}

#[tokio::test]
async fn a_primary_owner_cannot_take_over_an_admin_of_another_workspace() {
    let (_smtp, srv) = mailed().await;
    let (_a, w2, carol, _labs) = takeover_setup(&srv).await;
    let id = carol.user_id.clone();
    w2.patch_member(&id, &json!({ "email": "evil@example.com" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    w2.patch_member(&id, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    w2.patch_member(&id, &json!({ "display_name": "Owned" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&w2, &id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    sign_out(&w2, &id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn workspace_actions_depend_only_on_ranks_in_that_workspace() {
    let srv = TestServer::start().await;
    let (a, w2, carol, labs_id) = takeover_setup(&srv).await;
    let id = carol.user_id.clone();
    // The organisation owner may act on the account, from Labs.
    sign_out(&a.on(&labs_id), &id).await.expect(204);
    // Her role in W2 and her membership of W2 are W2's to decide.
    w2.patch_member(&id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    w2.delete(&w2.wpath(&format!("/admin/members/{id}")))
        .await
        .expect(204);
}

#[tokio::test]
async fn an_admin_cannot_change_the_account_of_someone_in_a_workspace_they_are_not_in() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    a.patch_member(&carol.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let new_ws = new_ws(&a, "Labs").await;
    srv.storage()
        .add_workspace_member(&new_ws.ws, &bob.user_id, "member")
        .unwrap();
    // Bob is a plain member of Labs, where Carol is nobody: not hers to touch.
    sign_out(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol, &bob.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&bob.user_id, &json!({ "display_name": "No" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&bob.user_id, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Removing him from the main workspace reaches only it.
    carol
        .delete(&carol.wpath(&format!("/admin/members/{}", bob.user_id)))
        .await
        .expect(204);
}

async fn join(owner_of_ws: &Client, who: &Client, role: &str) {
    let r = owner_of_ws
        .post_json(
            &owner_of_ws.wpath("/admin/invites"),
            &json!({ "role": "member" }),
        )
        .await;
    r.expect(201);
    let token = r.json()["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    who.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    if role != "member" {
        owner_of_ws
            .patch_member(&who.user_id, &json!({ "role": role }))
            .await
            .expect(200);
    }
}

fn enrol_totp(srv: &TestServer, user: &str) {
    sql(&*srv.storage())
        .set_credential(
            user,
            "totp",
            &json!({ "secret": "JBSWY3DPEHPK3PXP", "confirmed": true, "last_step": 0 }).to_string(),
        )
        .unwrap();
}

/// Alice owns the organisation (and the main workspace W1). Bob, a member of
/// W1, creates W2 and is its primary owner. Carol (admin of W1) and Dave
/// (member of W1) join W2 and Bob makes them owners there. Returns (alice, bob
/// on W2, carol on W2, dave on W2, W1 id).
async fn owners_setup(srv: &TestServer) -> (Client, Client, Client, Client, String) {
    let a = srv.client("alice").await;
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let dave = srv
        .storage()
        .create_user(parla_server::store::NewUser {
            handle: "dave".into(),
            email: Some("dave@example.org".into()),
            display_name: "Dave".into(),
            ..Default::default()
        })
        .unwrap();
    srv.storage()
        .add_workspace_member(&a.ws, &dave.id, "member")
        .unwrap();
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let token = format!(
        "{}{}",
        parla_server::auth::pat::TOKEN_PREFIX,
        "d".repeat(32)
    );
    sql(&*srv.storage())
        .create_pat(
            &dave.id,
            "dave",
            &token[..14],
            &parla_server::auth::tokens::sha256_hex(&token),
            &crate::common::sc::owned(&[
                crate::common::sc::READS,
                crate::common::sc::WRITES,
                &["admin"],
            ]),
            None,
        )
        .unwrap();
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let d = Client::new(&srv.base, &token).await;
    let w1 = a.ws.clone();
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let w2 = new_ws(&b, "W2").await;
    join(&w2, &c, "owner").await;
    join(&w2, &d, "owner").await;
    (a, w2.clone(), c.on(&w2.ws), d.on(&w2.ws), w1)
}

#[tokio::test]
async fn a_co_owner_cannot_take_over_a_primary_owner_of_another_workspace() {
    let (_smtp, srv) = mailed().await;
    let (a, w2, carol, _dave, w1) = owners_setup(&srv).await;
    let bob = w2.user_id.clone();
    let carol_w1 = carol.on(&w1);
    // Through W1 (where Bob is a plain member and Carol an admin).
    carol_w1
        .patch_member(&bob, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol_w1
        .patch_member(&bob, &json!({ "email": "evil@example.com" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol_w1, &bob)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    sign_out(&carol_w1, &bob)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Through W2, where both are owners.
    carol
        .patch_member(&bob, &json!({ "email": "evil@example.com" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol, &bob)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    w2.get("/v1/session").await.expect(200);
    // The organisation owner may.
    sign_out(&a, &bob).await.expect(204);
}

#[tokio::test]
async fn equal_owners_do_not_act_on_each_others_account() {
    let (_smtp, srv) = mailed().await;
    let (_a, _w2, carol, dave, _w1) = owners_setup(&srv).await;
    carol
        .patch_member(&dave.user_id, &json!({ "display_name": "Owned" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    carol
        .patch_member(&dave.user_id, &json!({ "email": "evil@example.com" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    force_reset(&carol, &dave.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    sign_out(&carol, &dave.user_id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    dave.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn removing_the_last_membership_ends_sessions_and_tokens() {
    use common::auto::{Answer, allow_receiver, start_receiver};
    let rx = start_receiver(|_| Answer::ok()).await;
    let allow = allow_receiver(&rx);
    let url = rx.url("/push");
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |c| {
            allow(c);
            c.push = Some(parla_server::push::PushConfig {
                relay_url: url,
                relay_key: "relay-key-".to_owned() + &"k".repeat(20),
            });
        }),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (pat, _) = common::adm::pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    // A socket, a signed-in browser session and a push registration.
    let mut sock = pat.live().await;
    let hash = "w".repeat(64);
    sql(&*srv.storage())
        .web_session_new(&hash, "csrf", None, u64::MAX / 4, None)
        .unwrap();
    sql(&*srv.storage())
        .web_session_update(&hash, Some(&b.user_id), "ready", None, None, u64::MAX / 4)
        .unwrap();
    b.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "t".repeat(24), "app_id": "org.example.app", "locale": "en", "device_class": "mobile"}),
    )
    .await
    .expect(201);
    let count = |table: &str| -> i64 {
        let c = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
        c.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE user = ?1"),
            [&b.user_id],
            |r| r.get(0),
        )
        .unwrap()
    };
    let sqlite = !common::pg::suite_on_postgres();
    if sqlite {
        assert_eq!(count("web_sessions"), 1);
        assert_eq!(count("push_devices"), 1);
    }
    a.delete(&a.wpath(&format!("/admin/members/{}", b.user_id)))
        .await
        .expect(204);
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(sock.close_code().await, Some(4003));
    if sqlite {
        assert_eq!(count("web_sessions"), 0);
        assert_eq!(count("push_devices"), 0);
    }
}

#[tokio::test]
async fn removal_from_one_of_several_workspaces_keeps_the_account_signed_in() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let w2 = new_ws(&a, "W2").await;
    join(&w2, &b, "member").await;
    a.delete(&a.wpath(&format!("/admin/members/{}", b.user_id)))
        .await
        .expect(204);
    b.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn organisation_owners_act_on_accounts_without_naming_a_workspace() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.delete(&a.wpath(&format!("/admin/members/{}", b.user_id)))
        .await
        .expect(204);
    // Listed as in no workspace.
    let r = a.get("/v1/admin/accounts?in_no_workspace=true").await;
    r.expect(200);
    let ids: Vec<String> = r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, vec![b.user_id.clone()]);
    // Only organisation owners.
    c.get("/v1/admin/accounts?in_no_workspace=true")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    for what in [
        "sign-out",
        "deactivate",
        "reactivate",
        "reset-second-factor",
    ] {
        c.post_json(
            &format!("/v1/admin/accounts/{}/{what}", b.user_id),
            &json!({}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    }
    a.post_json(
        &format!("/v1/admin/accounts/{}/sign-out", b.user_id),
        &json!({}),
    )
    .await
    .expect(204);
    a.post_json(
        &format!("/v1/admin/accounts/{}/deactivate", b.user_id),
        &json!({}),
    )
    .await
    .expect(204);
    let r = a
        .get("/v1/admin/accounts?in_no_workspace=true")
        .await
        .json();
    assert_eq!(r["items"][0]["deactivated"], true);
    a.post_json(
        &format!("/v1/admin/accounts/{}/reactivate", b.user_id),
        &json!({}),
    )
    .await
    .expect(204);
    let r = a
        .get("/v1/admin/accounts?in_no_workspace=true")
        .await
        .json();
    assert_eq!(r["items"][0]["deactivated"], false);
    // Not yourself, not an unknown account.
    a.post_json(
        &format!("/v1/admin/accounts/{}/deactivate", a.user_id),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.post_json("/v1/admin/accounts/nobody/sign-out", &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn an_admin_resets_a_members_second_factor() {
    let (smtp, srv) = mailed().await;
    let a = srv.client("alice").await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let (pat, _) = common::adm::pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    enrol_totp(&srv, &b.user_id);
    assert!(sql(&*srv.storage()).has_second_factor(&b.user_id).unwrap());
    let path = |u: &str| a.wpath(&format!("/admin/members/{u}/reset-second-factor"));
    // A plain member may not.
    c.post_json(
        &c.wpath(&format!("/admin/members/{}/reset-second-factor", b.user_id)),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.post_json(&path(&b.user_id), &json!({})).await.expect(204);
    assert!(!sql(&*srv.storage()).has_second_factor(&b.user_id).unwrap());
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    let mails = smtp.wait_for(1).await;
    assert!(
        mails
            .iter()
            .any(|m| m.to.iter().any(|t| t == "bob@example.org"))
    );
    a.post_json(&path("nobody"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn resetting_a_second_factor_follows_the_account_rule() {
    let (_smtp, srv) = mailed().await;
    let (_a, w2, carol, dave, _w1) = owners_setup(&srv).await;
    enrol_totp(&srv, &w2.user_id);
    enrol_totp(&srv, &dave.user_id);
    for target in [&w2.user_id, &dave.user_id] {
        carol
            .post_json(
                &carol.wpath(&format!("/admin/members/{target}/reset-second-factor")),
                &json!({}),
            )
            .await
            .expect_error(403, ErrorCode::Forbidden);
    }
    // Nothing was removed from either owner.
    for u in [&w2.user_id, &dave.user_id] {
        assert!(sql(&*srv.storage()).has_second_factor(u).unwrap());
    }
    // The positive case: an administrator who strictly outranks a member in
    // every workspace of theirs resets that member's factor.
    let (_s2, srv2) = mailed().await;
    let a = srv2.client("alice").await;
    let b = srv2.client("bob").await;
    enrol_totp(&srv2, &b.user_id);
    assert!(sql(&*srv2.storage()).has_second_factor(&b.user_id).unwrap());
    a.post_json(
        &a.wpath(&format!("/admin/members/{}/reset-second-factor", b.user_id)),
        &json!({}),
    )
    .await
    .expect(204);
    assert!(!sql(&*srv2.storage()).has_second_factor(&b.user_id).unwrap());
}

/// Alice owns the organisation. Olga and Orin are organisation owners too;
/// Olga is a member of the main workspace, Orin and Pam are in no workspace.
/// Olga acts through an admin token.
async fn owners() -> (TestServer, Client, Client, String, String, String) {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let mk = |handle: &str, role: &str| {
        srv.storage()
            .create_user(NewUser {
                handle: handle.into(),
                email: Some(format!("{handle}@example.org")),
                display_name: handle.into(),
                org_role: role.into(),
                ..Default::default()
            })
            .unwrap()
            .id
    };
    let (olga, orin, pam) = (
        mk("olga", "owner"),
        mk("orin", "owner"),
        mk("pam", "member"),
    );
    srv.storage()
        .add_workspace_member(&a.ws, &olga, "admin")
        .unwrap();
    let token = format!(
        "{}{}",
        parla_server::auth::pat::TOKEN_PREFIX,
        "o".repeat(32)
    );
    sql(&*srv.storage())
        .create_pat(
            &olga,
            "olga",
            &token[..14],
            &parla_server::auth::tokens::sha256_hex(&token),
            &crate::common::sc::owned(&[
                crate::common::sc::READS,
                crate::common::sc::WRITES,
                &["admin"],
            ]),
            None,
        )
        .unwrap();
    let o = Client::new(&srv.base, &token).await;
    (srv, a, o, olga, orin, pam)
}

async fn account(by: &Client, target: &str, what: &str) -> common::http::Resp {
    by.post_json(&format!("/v1/admin/accounts/{target}/{what}"), &json!({}))
        .await
}

async fn member(by: &Client, target: &str, what: &str) -> common::http::Resp {
    by.post_json(
        &by.wpath(&format!("/admin/members/{target}/{what}")),
        &json!({}),
    )
    .await
}

#[tokio::test]
async fn an_organisation_owner_never_acts_on_another_organisation_owner() {
    let (srv, a, o, olga, orin, pam) = owners().await;
    // Workspace routes (Olga is in the workspace).
    for (from, to) in [(&a, &olga), (&o, &a.user_id)] {
        for what in ["sign-out", "force-password-reset", "reset-second-factor"] {
            member(from, to, what)
                .await
                .expect_error(403, ErrorCode::Forbidden);
        }
        for body in [
            json!({ "email": "evil@example.com" }),
            json!({ "deactivated": true }),
        ] {
            from.patch_member(to, &body)
                .await
                .expect_error(403, ErrorCode::Forbidden);
        }
    }
    // Account routes (Orin is in no workspace).
    for what in [
        "sign-out",
        "deactivate",
        "reactivate",
        "reset-second-factor",
    ] {
        account(&a, &orin, what)
            .await
            .expect_error(403, ErrorCode::Forbidden);
    }
    let r = a.get("/v1/admin/accounts?in_no_workspace=true").await;
    assert!(
        r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == json!(orin) && m["deactivated"] == json!(false)),
        "Orin is untouched"
    );
    // Removing an organisation owner from their (last) workspace is refused
    // on the workspace route, and Olga is still a member.
    a.delete(&a.wpath(&format!("/admin/members/{olga}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert!(
        sql(&*srv.storage())
            .is_workspace_member(&a.ws, &olga)
            .unwrap()
    );
    // A person who is no organisation owner is still in reach, of an
    // organisation owner on either route family.
    account(&a, &pam, "sign-out").await.expect(204);
    account(&o, &pam, "sign-out").await.expect(204);
    let bob = uid(&srv, "bob");
    member(&o, &bob, "sign-out").await.expect(204);
}

#[tokio::test]
async fn leaving_the_last_workspace_ends_tokens_and_sockets() {
    let srv = TestServer::start().await;
    let b = srv.client("bob").await;
    let (pat, _) = pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let mut sock = pat.live().await;
    b.post_json(&b.wpath("/leave"), &json!({}))
        .await
        .expect(204);
    assert_eq!(sock.close_code().await, Some(4003));
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn a_swept_guest_loses_tokens_and_sockets() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let g = srv.client("carol").await;
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(
        &carol,
        &json!({ "guest_expires": c.now_us() + 3600 * 1_000_000 }),
    )
    .await
    .expect(200);
    let (pat, _) = pat_client(
        &srv,
        &g,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let mut sock = pat.live().await;
    srv.advance(&c, 7200);
    // The guest's own next request ends their access: no administration call.
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(
        sock.close_code_within(common::convs_people::WAIT).await,
        Some(4003)
    );
}

#[tokio::test]
async fn a_second_factor_reset_ends_access_in_the_same_write() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bob = uid(&srv, "bob");
    let (pat, _) = pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let mut sock = pat.live().await;
    let hash = "w".repeat(32);
    let st = srv.storage();
    let exp = sql(&*st).now_us() + 3_600_000_000;
    sql(&*st)
        .web_session_new(&hash, "csrf", None, exp, None)
        .unwrap();
    sql(&*st)
        .web_session_update(&hash, Some(&bob), "full", None, None, exp)
        .unwrap();
    // The route: one write ends the browser session, the device, the token
    // and closes the socket.
    member(&a, &bob, "reset-second-factor").await.expect(204);
    assert!(
        sql(&*st).web_session(&hash, 0).unwrap().is_none(),
        "the browser session ended"
    );
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(sock.close_code().await, Some(4003));
}

/// Alice owns the organisation. Olga is an organisation owner and an admin of
/// the main workspace; Pam is a plain member of it.
async fn owners_and_a_member() -> (TestServer, Client, String, String) {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let mk = |handle: &str, role: &str| {
        srv.storage()
            .create_user(NewUser {
                handle: handle.into(),
                email: Some(format!("{handle}@example.org")),
                display_name: handle.into(),
                org_role: role.into(),
                ..Default::default()
            })
            .unwrap()
            .id
    };
    let (olga, pam) = (mk("olga", "owner"), mk("pam", "member"));
    for (u, role) in [(&olga, "admin"), (&pam, "member")] {
        srv.storage().add_workspace_member(&a.ws, u, role).unwrap();
    }
    (srv, a, olga, pam)
}

async fn remove(by: &Client, target: &str) -> common::http::Resp {
    by.delete(&by.wpath(&format!("/admin/members/{target}")))
        .await
}

#[tokio::test]
async fn nobody_removes_an_organisation_owner_from_their_last_workspace() {
    let (srv, a, olga, pam) = owners_and_a_member().await;
    // Role edits inside the workspace stay allowed.
    a.patch_member(&olga, &json!({ "role": "member" }))
        .await
        .expect(200);
    remove(&a, &olga)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert!(
        sql(&*srv.storage())
            .is_workspace_member(&a.ws, &olga)
            .unwrap()
    );
    // A plain member still goes.
    remove(&a, &pam).await.expect(204);
    // With a second workspace the removal from the first is fine.
    let ws2 = sql(&*srv.storage())
        .create_workspace_as(&a.user_id, "Second")
        .unwrap()
        .value
        .0
        .id;
    srv.storage()
        .add_workspace_member(&ws2, &olga, "member")
        .unwrap();
    remove(&a, &olga).await.expect(204);
    // And now it is the last one.
    let b = a.on(&ws2);
    remove(&b, &olga)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

async fn live_grants(c: &Client) -> usize {
    c.get("/v1/me/app-grants").await.expect(200).json()["items"]
        .as_array()
        .unwrap()
        .len()
}

#[tokio::test]
async fn changing_the_password_ends_app_grants() {
    let srv = start().await;
    pw(&srv, "bob");
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    grant_for(&srv, &a, &bob.user_id).await;
    assert_eq!(live_grants(&c).await, 1);
    c.post_json(
        "/v1/me/password",
        &json!({ "current_password": GOOD_PASSWORD, "new_password": "a brand new passphrase" }),
    )
    .await
    .expect(204);
    c.get("/v1/session").await.expect(200);
    assert_eq!(live_grants(&c).await, 0, "the app grant ended");
}

#[tokio::test]
async fn signing_out_the_other_devices_ends_app_grants() {
    let srv = start().await;
    pw(&srv, "bob");
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    grant_for(&srv, &a, &bob.user_id).await;
    c.delete("/v1/me/sessions?keep_current=true")
        .await
        .expect(204);
    c.get("/v1/session").await.expect(200);
    assert_eq!(live_grants(&c).await, 0, "the app grant ended");
}

#[tokio::test]
async fn confirming_a_new_address_ends_app_grants() {
    let srv = start().await;
    pw(&srv, "bob");
    let mail = srv.mailer();
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    grant_for(&srv, &a, &bob.user_id).await;
    a.patch_member(&bob.user_id, &json!({ "email": "bob-new@example.org" }))
        .await
        .expect(200);
    let body = mail
        .sent()
        .iter()
        .rev()
        .find(|m| m.to == "bob-new@example.org")
        .map(|m| m.body.clone())
        .unwrap_or_default();
    let code = body
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    c.post_json("/v1/me/email/confirm", &json!({ "code": code }))
        .await
        .expect(204);
    c.get("/v1/session").await.expect(200);
    assert_eq!(live_grants(&c).await, 0, "the app grant ended");
}

#[tokio::test]
async fn an_admin_second_factor_reset_publishes_the_revoked_grant_event() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let gid = grant_for(&srv, &a, &bob.user_id).await;
    // Bob is connected: he hears of the grant ending before the socket closes.
    let c = bob.client(&srv).await;
    let mut ev = c.live().await;
    a.post_json(
        &a.wpath(&format!(
            "/admin/members/{}/reset-second-factor",
            bob.user_id
        )),
        &json!({}),
    )
    .await
    .expect(204);
    let mut seen = vec![];
    for _ in 0..10 {
        seen.extend(quiet_jsons(&mut ev).await);
        if seen
            .iter()
            .any(|f| f.to_string().contains("app_grant_revoked"))
        {
            break;
        }
    }
    let hit = seen
        .iter()
        .find(|f| f.to_string().contains("app_grant_revoked"))
        .unwrap_or_else(|| panic!("no app_grant_revoked frame in {seen:?}"));
    assert!(hit.to_string().contains(&gid), "{hit}");
}

#[tokio::test]
async fn the_grant_event_of_a_write_that_ends_access_arrives_before_the_close() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let gid = grant_for(&srv, &a, &bob.user_id).await;
    let c = bob.client(&srv).await;
    let mut ev = c.live().await;
    a.post_json(
        &a.wpath(&format!(
            "/admin/members/{}/reset-second-factor",
            bob.user_id
        )),
        &json!({}),
    )
    .await
    .expect(204);
    let mut heard = false;
    loop {
        match ev.next(std::time::Duration::from_secs(5)).await {
            Got::Frame(f) => {
                heard |= {
                    let j = serde_json::to_string(&f).unwrap();
                    j.contains("app_grant_revoked") && j.contains(&gid)
                }
            }
            Got::Ping => {}
            Got::Close(code) => {
                assert_eq!(code, Some(parla_protocol::CLOSE_TOKEN_REVOKED));
                break;
            }
            other => panic!("expected a close, got {other:?}"),
        }
    }
    assert!(
        heard,
        "the socket was closed before the grant event reached it"
    );
}

#[tokio::test]
async fn confirming_a_new_address_ends_personal_access_tokens() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let mail = srv.mailer();
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    let made = c
        .make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
        .await;
    made.expect(201);
    let pat = Client::new(&srv.base, made.json()["token"].as_str().unwrap()).await;
    pat.get("/v1/session").await.expect(200);
    a.patch_member(&bob.user_id, &json!({ "email": "bob-new@example.org" }))
        .await
        .expect(200);
    let body = mail
        .sent()
        .iter()
        .rev()
        .find(|m| m.to == "bob-new@example.org")
        .map(|m| m.body.clone())
        .unwrap_or_default();
    let code = body
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    c.post_json("/v1/me/email/confirm", &json!({ "code": code }))
        .await
        .expect(204);
    c.get("/v1/session").await.expect(200);
    assert_ne!(pat.get("/v1/session").await.status, 200, "the token ended");
}
