//! Invites (links and email), open sign-up, email verification: invites that
//! name conversations, single-conversation guests, admin invites, notes,
//! resending, and the checks made when an invite is accepted.

use crate::common;

use common::accounts::{GUEST_PW, PW as MEMBER_PW, invite_token, invite_url, new_ws};
use common::adm::{pat_client, uid};
use common::auth::*;
use common::convs_people::{SEC, clock};
use common::http::{Client, TestServer};
use parla_protocol::ErrorCode;
use parla_server::auth::CapturingMailer;
use parla_server::store::{NewUser, sql};
use serde_json::{Value, json};
use std::sync::Arc;

const NEW_PW: &str = "newcomer passphrase";

async fn server() -> TestServer {
    start().await
}

async fn create(srv: &TestServer, who: &str, body: Value) -> common::http::Resp {
    let c = Client::new(&srv.base, &format!("tok-{who}")).await;
    c.post_json(&c.wpath("/admin/invites"), &body).await
}

fn path_of(srv: &TestServer, url: &str) -> String {
    url.strip_prefix(&srv.base).unwrap().to_owned()
}

fn join_form<'a>(
    csrf: &'a str,
    handle: &'a str,
    email: &'a str,
    pw: &'a str,
) -> Vec<(&'static str, &'a str)> {
    vec![
        ("csrf", csrf),
        ("handle", handle),
        ("display_name", "New Person"),
        ("email", email),
        ("password", pw),
    ]
}

#[tokio::test]
async fn an_invite_link_creates_an_account_in_the_default_channels() {
    let srv = server().await;
    let r = create(&srv, "alice", json!({ "role": "member" }))
        .await
        .expect(201)
        .json();
    let url = r["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&format!("{}/invite/", srv.base)));
    assert_eq!(r["emailed"], false);
    assert_eq!(r["role"], "member");
    assert!(r.get("token_hash").is_none());
    let path = path_of(&srv, &url);

    let mut b = Browser::new(&srv);
    let p = b.get(&path).await;
    assert_eq!(p.status, 200);
    assert_eq!(p.header("referrer-policy"), "same-origin");
    let p = b
        .post(
            &path,
            &join_form(&p.csrf(), "newbie", "newbie@example.org", NEW_PW),
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);

    // The account can sign in and is in the workspace's general channel.
    let s = sign_in(&srv, "newbie", NEW_PW).await;
    assert_eq!(s.scope, "chat");
    let c = s.client(&srv).await;
    let boot = c.bootstrap().await;
    assert!(
        boot.conversations
            .iter()
            .any(|c| c.name.as_deref() == Some("general"))
    );

    // A link without an address allows many uses by default.
    let r = create(&srv, "alice", json!({})).await.expect(201).json();
    assert_eq!(r["max_uses"], 100);
}

#[tokio::test]
async fn an_exhausted_invite_is_gone() {
    let srv = server().await;
    let r = create(&srv, "alice", json!({ "max_uses": 1 }))
        .await
        .expect(201)
        .json();
    let path = path_of(&srv, r["url"].as_str().unwrap());
    let mut b = Browser::new(&srv);
    let p = b.get(&path).await;
    let csrf = p.csrf();
    assert_eq!(
        b.post(
            &path,
            &join_form(&csrf, "first", "first@example.org", NEW_PW)
        )
        .await
        .status,
        200
    );
    // The page is gone, and so is a post with a still-valid session.
    assert_eq!(Browser::new(&srv).get(&path).await.status, 410);
    let p = b
        .post(
            &path,
            &join_form(&csrf, "second", "second@example.org", NEW_PW),
        )
        .await;
    assert_eq!(p.status, 410);
    assert!(
        sql(&*srv.storage())
            .find_user_by_login("second")
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_multi_use_invite_counts_its_uses() {
    let srv = server().await;
    let r = create(&srv, "alice", json!({ "max_uses": 2 }))
        .await
        .expect(201)
        .json();
    let path = path_of(&srv, r["url"].as_str().unwrap());
    for (k, h) in ["one", "two", "three"].iter().enumerate() {
        let mut b = Browser::new(&srv);
        let p = b.get(&path).await;
        if k == 2 {
            assert_eq!(p.status, 410);
            break;
        }
        let email = format!("{h}@example.org");
        let p = b
            .post(&path, &join_form(&p.csrf(), h, &email, NEW_PW))
            .await;
        assert_eq!(p.status, 200);
    }
    let alice = Client::new(&srv.base, "tok-alice").await;
    let list = alice
        .get(&alice.wpath("/admin/invites"))
        .await
        .expect(200)
        .json();
    assert_eq!(list["items"][0]["uses"], 2);
}

#[tokio::test]
async fn an_expired_invite_is_gone() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| c.auth.anon_session_ttl_s = 86_400).await;
    let r = create(&srv, "alice", json!({ "expires_in_s": 3600 }))
        .await
        .expect(201)
        .json();
    let path = path_of(&srv, r["url"].as_str().unwrap());
    let mut b = Browser::new(&srv);
    let p = b.get(&path).await;
    assert_eq!(p.status, 200);
    let csrf = p.csrf();
    srv.advance(&clk, 3601);
    assert_eq!(Browser::new(&srv).get(&path).await.status, 410);
    let p = b
        .post(&path, &join_form(&csrf, "late", "late@example.org", NEW_PW))
        .await;
    assert_eq!(p.status, 410);
}

#[tokio::test]
async fn revoked_and_unknown_invites() {
    let srv = server().await;
    let alice = Client::new(&srv.base, "tok-alice").await;
    let r = create(&srv, "alice", json!({})).await.expect(201).json();
    let path = path_of(&srv, r["url"].as_str().unwrap());
    let id = r["id"].as_str().unwrap();
    let list = alice
        .get(&alice.wpath("/admin/invites"))
        .await
        .expect(200)
        .json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(
        list["items"][0].get("url").is_none(),
        "the link is shown once"
    );
    alice
        .delete(&alice.wpath(&format!("/admin/invites/{id}")))
        .await
        .expect(204);
    assert_eq!(Browser::new(&srv).get(&path).await.status, 410);
    let list = alice
        .get(&alice.wpath("/admin/invites"))
        .await
        .expect(200)
        .json();
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
    alice
        .delete(&alice.wpath(&format!("/admin/invites/{id}")))
        .await
        .expect(404);
    assert_eq!(
        Browser::new(&srv).get("/invite/never-issued").await.status,
        404
    );
}

#[tokio::test]
async fn only_workspace_admins_manage_invites() {
    let srv = server().await;
    create(&srv, "bob", json!({})).await.expect(403);
    let bob = Client::new(&srv.base, "tok-bob").await;
    bob.get(&bob.wpath("/admin/invites")).await.expect(403);
    let c = Client::raw(&srv.base, "").without_token();
    c.get("/v1/workspaces/w_x/admin/invites").await.expect(401);
    // Bad input.
    create(&srv, "alice", json!({ "role": "owner" }))
        .await
        .expect(400);
    create(&srv, "alice", json!({ "email": "not-an-address" }))
        .await
        .expect(400);
}

#[tokio::test]
async fn an_invite_needs_a_good_password_and_a_free_handle() {
    let srv = server().await;
    let r = create(&srv, "alice", json!({})).await.expect(201).json();
    let path = path_of(&srv, r["url"].as_str().unwrap());
    let mut b = Browser::new(&srv);
    let csrf = b.get(&path).await.csrf();
    assert_eq!(
        b.post(&path, &join_form(&csrf, "newbie", "n@example.org", "short"))
            .await
            .status,
        400
    );
    assert_eq!(
        b.post(&path, &join_form(&csrf, "alice", "n@example.org", NEW_PW))
            .await
            .status,
        409
    );
    assert_eq!(
        b.post(
            &path,
            &join_form(&csrf, "bad handle!", "n@example.org", NEW_PW)
        )
        .await
        .status,
        400
    );
    assert_eq!(
        b.post(&path, &join_form(&csrf, "newbie", "n@example.org", NEW_PW))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn email_invites_are_mailed_and_fix_the_address() {
    let srv = server().await;
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let r = create(
        &srv,
        "alice",
        json!({ "email": "Guest@Example.org", "role": "guest" }),
    )
    .await
    .expect(201)
    .json();
    assert_eq!(r["emailed"], true);
    assert_eq!(r["email"], "guest@example.org");
    assert_eq!(r["max_uses"], 1);
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "guest@example.org");
    let url = r["url"].as_str().unwrap();
    assert!(sent[0].body.contains(url));
    let path = path_of(&srv, url);
    let mut b = Browser::new(&srv);
    let p = b.get(&path).await;
    assert!(p.body.contains("guest@example.org"));
    // Whatever address the form sends, the invited one is used.
    let p = b
        .post(
            &path,
            &join_form(&p.csrf(), "gast", "other@example.org", NEW_PW),
        )
        .await;
    assert_eq!(p.status, 200);
    let u = sql(&*srv.storage())
        .find_user_by_login("guest@example.org")
        .unwrap()
        .unwrap();
    assert_eq!(u.handle, "gast");
    assert_eq!(u.org_role, "guest");
    assert!(
        sql(&*srv.storage())
            .find_user_by_login("other@example.org")
            .unwrap()
            .is_none()
    );
    let c = sign_in(&srv, "gast", NEW_PW).await.client(&srv).await;
    assert_eq!(
        c.get("/v1/session").await.json()["workspaces"][0]["role"],
        "guest"
    );
}

#[tokio::test]
async fn without_mail_an_email_invite_is_just_a_link() {
    let srv = server().await;
    let r = create(&srv, "alice", json!({ "email": "x@example.org" }))
        .await
        .expect(201)
        .json();
    assert_eq!(r["emailed"], false);
    assert!(r["url"].as_str().unwrap().contains("/invite/"));
}

#[tokio::test]
async fn guessing_invite_tokens_is_throttled() {
    let srv = start_with(|c| c.auth.throttle.free_address = 3).await;
    for k in 0..4 {
        assert_eq!(
            Browser::new(&srv)
                .get(&format!("/invite/guess{k}"))
                .await
                .status,
            404
        );
    }
    assert_eq!(Browser::new(&srv).get("/invite/guess9").await.status, 429);
}

// ------------------------------------------------------------- open sign-up

fn signup_form<'a>(csrf: &'a str, email: &'a str, handle: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![
        ("csrf", csrf),
        ("email", email),
        ("handle", handle),
        ("display_name", "Walk In"),
        ("password", NEW_PW),
    ]
}

#[tokio::test]
async fn open_sign_up_is_off_unless_the_workspace_allows_it() {
    let srv = server().await;
    assert_eq!(Browser::new(&srv).get("/signup").await.status, 403);
    let mut b = Browser::new(&srv);
    assert_eq!(
        b.post("/signup", &signup_form("x", "w@example.org", "walkin"))
            .await
            .status,
        403
    );
    let p = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    assert!(!p.body.contains("Create an account"));
}

#[tokio::test]
async fn open_sign_up_can_be_limited_to_email_domains() {
    let srv = server().await;
    let s = srv.storage();
    sql(&*s).set_auth_setting("signup", "open").unwrap();
    sql(&*s)
        .set_auth_setting("signup_domains", "corp.example, partner.example")
        .unwrap();
    // A domain list proves nothing without mail to check the address: sign-up
    // stays closed until the server can send it.
    let p = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    assert!(!p.body.contains("Create an account"));
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let p = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    assert!(p.body.contains("Create an account"));
    let mut b = Browser::new(&srv);
    let csrf = b.get("/signup").await.csrf();
    let p = b
        .post(
            "/signup",
            &signup_form(&csrf, "w@elsewhere.example", "walkin"),
        )
        .await;
    assert_eq!(p.status, 400);
    assert!(sql(&*s).find_user_by_login("walkin").unwrap().is_none());
    let p = b
        .post("/signup", &[("csrf", &csrf), ("email", "w@corp.example")])
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    let code: String = mailer.take()[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    let mut form = signup_form(&csrf, "w@corp.example", "walkin");
    form.push(("code", &code));
    let p = b.post("/signup", &form).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let c = sign_in(&srv, "walkin", NEW_PW).await.client(&srv).await;
    assert!(
        c.bootstrap()
            .await
            .conversations
            .iter()
            .any(|c| c.name.as_deref() == Some("general"))
    );
}

#[tokio::test]
async fn sign_up_with_mail_checks_an_emailed_code() {
    let srv = server().await;
    sql(&*srv.storage())
        .set_auth_setting("signup", "open")
        .unwrap();
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let mut b = Browser::new(&srv);
    let csrf = b.get("/signup").await.csrf();
    // Step one asks for the address only.
    let p = b
        .post("/signup", &[("csrf", &csrf), ("email", "walk@example.org")])
        .await;
    assert_eq!(p.status, 200);
    assert!(p.body.contains("name=\"code\""));
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    let code: String = sent[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned();
    let mut form = signup_form(&csrf, "walk@example.org", "walker");
    // A wrong code creates nothing.
    form.push(("code", "000000"));
    assert_eq!(b.post("/signup", &form).await.status, 401);
    assert!(
        sql(&*srv.storage())
            .find_user_by_login("walker")
            .unwrap()
            .is_none()
    );
    form.pop();
    form.push(("code", &code));
    assert_eq!(b.post("/signup", &form).await.status, 200);
    sign_in(&srv, "walker", NEW_PW).await;
    // The code is single use.
    let mut form = signup_form(&csrf, "walk@example.org", "walker2");
    form.push(("code", &code));
    assert_eq!(b.post("/signup", &form).await.status, 401);
}

#[tokio::test]
async fn sign_up_does_not_reveal_registered_addresses() {
    let srv = server().await;
    sql(&*srv.storage())
        .set_auth_setting("signup", "open")
        .unwrap();
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let mut pages = vec![];
    for email in ["alice@example.org", "fresh@example.org"] {
        let mut b = Browser::new(&srv);
        let csrf = b.get("/signup").await.csrf();
        let p = b
            .post("/signup", &[("csrf", &csrf), ("email", email)])
            .await;
        pages.push((p.status, p.normalised().replace(email, "ADDR")));
    }
    assert_eq!(pages[0], pages[1]);
    assert_eq!(mailer.sent().len(), 1);
}

fn guest_join_form<'a>(
    csrf: &'a str,
    handle: &'a str,
    email: &'a str,
) -> Vec<(&'static str, &'a str)> {
    vec![
        ("csrf", csrf),
        ("handle", handle),
        ("display_name", "Invited Person"),
        ("email", email),
        ("password", GUEST_PW),
    ]
}

async fn make_invite(c: &Client, body: Value) -> common::http::Resp {
    c.post_json(&c.wpath("/admin/invites"), &body).await
}

/// Accepts the invite behind `url` as a new account and signs it in.
async fn accept(srv: &TestServer, url: &str, handle: &str) -> Client {
    let path = url.strip_prefix(&srv.base).unwrap().to_owned();
    let mut b = Browser::new(srv);
    let p = b.get(&path).await;
    let email = format!("{handle}@example.com");
    let p = b
        .post(&path, &guest_join_form(&p.csrf(), handle, &email))
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    sign_in(srv, handle, GUEST_PW).await.client(srv).await
}

async fn names(c: &Client) -> Vec<String> {
    let mut n: Vec<String> = c
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .filter_map(|x| x.name)
        .collect();
    n.sort();
    n
}

#[tokio::test]
async fn an_invite_names_conversations_a_guest_joins_only_those() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let one = a.create_channel("proj-one", "channel", &[]).await;
    let two = a.create_channel("proj-two", "private", &[]).await;
    let _three = a.create_channel("proj-three", "channel", &[]).await;
    let r = make_invite(
        &a,
        json!({ "role": "guest", "conversations": [one.id, two.id] }),
    )
    .await
    .expect(201)
    .json();
    assert_eq!(r["conversations"], json!([one.id, two.id]));
    assert_eq!(r["guest_kind"], "multi");
    let g = accept(&srv, r["url"].as_str().unwrap(), "multi-guest").await;
    assert_eq!(names(&g).await, vec!["proj-one", "proj-two"]);
    // A multi-conversation guest can be added to more.
    let three = a.conversation("proj-three").await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", three.id)),
        &json!({ "user_ids": [g.user_id] }),
    )
    .await
    .expect(200);
    assert_eq!(names(&g).await, vec!["proj-one", "proj-three", "proj-two"]);
}

#[tokio::test]
async fn a_member_invite_with_conversations_adds_them_to_the_defaults() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let one = a.create_channel("proj-one", "channel", &[]).await;
    let r = make_invite(&a, json!({ "role": "member", "conversations": [one.id] }))
        .await
        .expect(201)
        .json();
    let m = accept(&srv, r["url"].as_str().unwrap(), "plain-member").await;
    let n = names(&m).await;
    assert!(n.contains(&"general".to_owned()) && n.contains(&"proj-one".to_owned()));
}

#[tokio::test]
async fn a_single_conversation_guest_is_in_exactly_one_conversation() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let one = a.create_channel("solo-one", "channel", &[]).await;
    let two = a.create_channel("solo-two", "channel", &[]).await;
    // Exactly one conversation is required.
    make_invite(&a, json!({ "role": "guest", "guest_kind": "single" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    make_invite(
        &a,
        json!({ "role": "guest", "guest_kind": "single", "conversations": [one.id, two.id] }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // Only guests have a kind.
    make_invite(
        &a,
        json!({ "role": "member", "guest_kind": "single", "conversations": [one.id] }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let r = make_invite(
        &a,
        json!({ "role": "guest", "guest_kind": "single", "conversations": [one.id] }),
    )
    .await
    .expect(201)
    .json();
    assert_eq!(r["guest_kind"], "single");
    let g = accept(&srv, r["url"].as_str().unwrap(), "solo-guest").await;
    assert_eq!(names(&g).await, vec!["solo-one"]);
    // Every path that adds a member refuses a second conversation.
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", two.id)),
        &json!({ "user_ids": [g.user_id] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.post_json(
        &a.wpath("/conversations"),
        &json!({ "kind": "private", "name": "sneaky", "member_ids": [g.user_id] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(names(&g).await, vec!["solo-one"]);
    // An admin converts the guest; then more conversations are allowed.
    a.patch_member(&g.user_id, &json!({ "guest_kind": "multi" }))
        .await
        .expect(200);
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", two.id)),
        &json!({ "user_ids": [g.user_id] }),
    )
    .await
    .expect(200);
    assert_eq!(names(&g).await, vec!["solo-one", "solo-two"]);
    // A member cannot convert, and a plain member has no kind.
    let b = srv.client("bob").await;
    b.patch_member(&g.user_id, &json!({ "guest_kind": "single" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&user_id(&srv, "bob"), &json!({ "guest_kind": "single" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn a_guest_in_several_conversations_cannot_become_single() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let carol = user_id(&srv, "carol");
    a.create_channel("keep-x", "channel", &[&carol]).await;
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(&carol, &json!({ "guest_kind": "single" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn the_inviter_must_be_allowed_to_add_people_to_each_conversation() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.set_perm("invite_workspace", "members").await;
    let b = srv.client("bob").await;
    // alice-only private channel: bob is not in it.
    let hidden = a.create_channel("alice-only", "private", &[]).await;
    make_invite(&b, json!({ "conversations": [hidden.id] }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // A public channel bob is not in: join first.
    let public = a.create_channel("open-one", "channel", &[]).await;
    make_invite(&b, json!({ "conversations": [public.id] }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A private channel bob is in, when adding people to private channels is
    // for admins.
    let mine = a
        .create_channel("shared-private", "private", &[&b.user_id])
        .await;
    a.set_perm("invite", "admins").await;
    make_invite(&b, json!({ "conversations": [mine.id] }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.set_perm("invite", "members").await;
    make_invite(&b, json!({ "conversations": [mine.id] }))
        .await
        .expect(201);
    // Unknown ids, direct conversations and long lists are refused.
    make_invite(&a, json!({ "conversations": ["cv_nope"] }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let dm = a.dm_with(&b).await;
    make_invite(&a, json!({ "conversations": [dm] }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let many: Vec<String> = (0..60).map(|n| format!("cv_{n}")).collect();
    make_invite(&a, json!({ "conversations": many }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn guest_expiry_still_ends_a_guest_invited_to_conversations() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let one = a.create_channel("temp-one", "channel", &[]).await;
    let r = make_invite(&a, json!({ "role": "guest", "conversations": [one.id] }))
        .await
        .expect(201)
        .json();
    let g = accept(&srv, r["url"].as_str().unwrap(), "temp-guest").await;
    let soon = common::convs_people::T0 + 3600 * common::convs_people::SEC;
    a.patch_member(&g.user_id, &json!({ "guest_expires": soon }))
        .await
        .expect(200);
    srv.advance(&clk, 3601);
    let list = a.get(&a.wpath("/admin/members?role=guest")).await.json();
    assert!(list["items"].as_array().unwrap().is_empty());
}

const PW: &str = "newcomer passphrase";

async fn invite_json(a: &Client, body: Value) -> Value {
    a.post_json(&a.wpath("/admin/invites"), &body)
        .await
        .expect(201)
        .json()
}

#[tokio::test]
async fn resending_an_invite_replaces_its_token_and_mails_it() {
    let srv = start().await;
    let mailer = std::sync::Arc::new(parla_server::auth::CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let a = srv.client("alice").await;
    let inv = invite_json(&a, json!({"email": "new@example.org", "role": "member"})).await;
    let old = path_of(&srv, inv["url"].as_str().unwrap());
    mailer.take();
    let r = a
        .post_json(
            &format!("/v1/admin/invites/{}/resend", inv["id"].as_str().unwrap()),
            &json!({}),
        )
        .await;
    r.expect(200);
    let v = r.json();
    assert_eq!(v["id"], inv["id"]);
    assert_eq!(v["emailed"], true, "{v}");
    let url = v["url"].as_str().unwrap();
    assert_ne!(path_of(&srv, url), old);
    assert!(v["expires"].as_u64().unwrap() >= inv["expires"].as_u64().unwrap());
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "new@example.org");
    assert!(sent[0].body.contains(url));
    // The old link is dead, the new one works (and is single use).
    let mut b = common::auth::Browser::new(&srv);
    assert_eq!(b.get(&old).await.status, 404);
    let mut b = common::auth::Browser::new(&srv);
    let p = b.get(&path_of(&srv, url)).await;
    assert_eq!(p.status, 200, "{}", p.body);
    // Still listed once, with no token in it.
    let listed = a.get(&a.wpath("/admin/invites")).await.expect(200).json();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert!(listed["items"][0].get("url").is_none());
}

#[tokio::test]
async fn a_resent_link_invite_returns_the_new_link_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let inv = invite_json(&a, json!({})).await;
    let r = a
        .post_json(
            &format!("/v1/admin/invites/{}/resend", inv["id"].as_str().unwrap()),
            &json!({}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["emailed"], false);
    assert_ne!(r["url"], inv["url"]);
}

#[tokio::test]
async fn an_accepted_or_revoked_invite_is_not_resent() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let resend = |id: String| {
        let a = a.clone();
        async move {
            a.post_json(&format!("/v1/admin/invites/{id}/resend"), &json!({}))
                .await
        }
    };
    // Revoked.
    let inv = invite_json(&a, json!({"email": "r@example.org"})).await;
    let id = inv["id"].as_str().unwrap().to_owned();
    a.delete(&a.wpath(&format!("/admin/invites/{id}")))
        .await
        .expect(204);
    resend(id).await.expect_error(409, ErrorCode::Conflict);
    // Accepted (single use).
    let inv = invite_json(&a, json!({"email": "u@example.org"})).await;
    let mut b = common::auth::Browser::new(&srv);
    let path = path_of(&srv, inv["url"].as_str().unwrap());
    let p = b.get(&path).await;
    let p = b
        .post(
            &path,
            &[
                ("csrf", p.csrf().as_str()),
                ("handle", "newbie"),
                ("display_name", "New"),
                ("email", "u@example.org"),
                ("password", PW),
            ],
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    resend(inv["id"].as_str().unwrap().to_owned())
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Unknown.
    resend("inv_nope".into())
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn resending_needs_the_rights_to_invite_and_is_rate_limited() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let inv = invite_json(&a, json!({"email": "x@example.org"})).await;
    let path = format!("/v1/admin/invites/{}/resend", inv["id"].as_str().unwrap());
    // A plain member may not (the workspace policy keeps invites to admins).
    c.post_json(&path, &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An admin may, once; a second resend at once waits.
    a.post_json(&path, &json!({})).await.expect(200);
    let r = a.post_json(&path, &json!({})).await;
    r.expect_error(429, ErrorCode::RateLimited);
    assert!(r.headers.get("retry-after").is_some());
    // A read-only token is refused.
    let (ro, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    ro.post_json(&path, &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn an_invite_note_is_bounded_plain_text_and_in_the_mail() {
    let srv = start().await;
    let mail = srv.mailer();
    let a = srv.client("alice").await;
    let wp = a.wpath("/admin/invites");
    let too_long = "n".repeat(501);
    a.post_json(&wp, &json!({"email": "x@example.org", "message": too_long}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_json(
        &wp,
        &json!({"email": "x@example.org", "message": "a\u{7}b"}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let note = "Welcome to the team, we saved you a desk.\nSee you Monday.";
    let r = a
        .post_json(&wp, &json!({"email": "x@example.org", "message": note}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["message"], note);
    let sent = mail.take();
    let m = sent.iter().find(|m| m.to == "x@example.org").expect("mail");
    assert!(m.body.contains(note), "{}", m.body);
    assert!(m.body.contains(r["url"].as_str().unwrap()));
    // Without a note the mail is the plain one.
    a.post_json(&wp, &json!({"email": "y@example.org"}))
        .await
        .expect(201);
    let sent = mail.take();
    let m = sent.iter().find(|m| m.to == "y@example.org").unwrap();
    assert!(!m.body.contains("note"), "{}", m.body);
    // The listing shows the note.
    let list = a.get(&wp).await.expect(200).json();
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["message"] == note)
    );
}

#[tokio::test]
async fn an_approved_invite_request_can_carry_a_note() {
    let srv = start().await;
    let mail = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_settings(&json!({"permissions": {"invite_workspace": "admins"}}))
        .await
        .expect(200);
    let r = b
        .wpost("/invite-requests", &json!({"email": "friend@example.org"}))
        .await
        .expect(201)
        .json();
    let id = r["id"].as_str().unwrap().to_owned();
    a.wpost(
        &format!("/invite-requests/{id}/approve"),
        &json!({"message": "Glad you asked."}),
    )
    .await
    .expect(200);
    let sent = mail.take();
    let m = sent.iter().find(|m| m.to == "friend@example.org").unwrap();
    assert!(m.body.contains("Glad you asked."), "{}", m.body);
}

/// Creates a user that is in no workspace and can sign in with `PW`.
fn outsider(srv: &TestServer, handle: &str) {
    srv.storage()
        .create_user(NewUser {
            handle: handle.into(),
            email: Some(format!("{handle}@example.org")),
            display_name: handle.into(),
            ..NewUser::default()
        })
        .unwrap();
    give_password(srv, handle, MEMBER_PW);
}

#[tokio::test]
async fn only_owners_create_admin_invites() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "admin" }))
        .await
        .expect(200);
    let b = srv.client("bob").await;
    b.post_json(&b.wpath("/admin/invites"), &json!({ "role": "admin" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.post_json(&b.wpath("/admin/invites"), &json!({ "role": "member" }))
        .await
        .expect(201);
    a.post_json(&a.wpath("/admin/invites"), &json!({ "role": "admin" }))
        .await
        .expect(201);
}

#[tokio::test]
async fn an_admin_invite_of_a_demoted_creator_does_not_make_an_admin() {
    let srv = start().await;
    let a = srv.client("alice").await;
    // Carol is a second owner who makes an admin invite, then is demoted.
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "owner" }))
        .await
        .expect(200);
    let c = srv.client("carol").await;
    let inv = c
        .post_json(&c.wpath("/admin/invites"), &json!({ "role": "admin" }))
        .await
        .expect(201)
        .json();
    a.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect(200);
    let token = inv["url"].as_str().unwrap().rsplit('/').next().unwrap();
    outsider(&srv, "erin");
    let e = sign_in(&srv, "erin", MEMBER_PW).await.raw(&srv);
    let r = e
        .post_json("/v1/invites/accept", &json!({ "token": token }))
        .await;
    assert_ne!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let role = srv.storage().workspace_role(&a.ws, &uid(&srv, "erin"));
    assert_ne!(role.unwrap().as_deref(), Some("admin"));
}

#[tokio::test]
async fn open_sign_up_with_a_domain_list_needs_a_mailer() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_settings(&json!({ "open_signup": true, "allowed_email_domains": ["example.org"] }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Either setting alone is fine.
    a.patch_settings(&json!({ "open_signup": true }))
        .await
        .expect(200);
    a.patch_settings(&json!({ "allowed_email_domains": ["example.org"] }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn an_unverified_sign_up_cannot_claim_an_address_bound_invite() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_settings(&json!({ "open_signup": true }))
        .await
        .expect(200);
    let inv = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({ "email": "victim@example.org" }),
        )
        .await
        .expect(201)
        .json();
    let token = inv["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let mut b = Browser::new(&srv);
    let csrf = b.get("/signup").await.csrf();
    let p = b
        .post(
            "/signup",
            &[
                ("csrf", &csrf),
                ("email", "victim@example.org"),
                ("handle", "squatter"),
                ("display_name", "S"),
                ("password", "squatter passphrase"),
            ],
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    // Squatter is already in the only workspace; use a second one to join.
    let new_ws = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await
        .expect(201)
        .json();
    let l = a.on(new_ws["id"].as_str().unwrap());
    let inv = l
        .post_json(
            &l.wpath("/admin/invites"),
            &json!({ "email": "victim@example.org" }),
        )
        .await
        .expect(201)
        .json();
    let _ = token;
    let token = inv["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let s = sign_in(&srv, "squatter", "squatter passphrase")
        .await
        .raw(&srv);
    s.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_new_sign_up_code_replaces_the_earlier_ones() {
    let srv = start().await;
    sql(&*srv.storage())
        .set_auth_setting("signup", "open")
        .unwrap();
    let mailer = std::sync::Arc::new(parla_server::auth::CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let code_of = |m: &parla_server::auth::Mail| -> String {
        m.body
            .split(|c: char| !c.is_ascii_digit())
            .find(|w| w.len() == 6)
            .unwrap()
            .to_owned()
    };
    let mut b = Browser::new(&srv);
    let csrf = b.get("/signup").await.csrf();
    for _ in 0..2 {
        b.post("/signup", &[("csrf", &csrf), ("email", "walk@example.org")])
            .await;
    }
    let sent = mailer.take();
    assert_eq!(sent.len(), 2);
    let (first, second) = (code_of(&sent[0]), code_of(&sent[1]));
    let form = |code: &'static str| {
        vec![
            ("csrf", csrf.as_str()),
            ("email", "walk@example.org"),
            ("handle", "walker"),
            ("display_name", "W"),
            ("password", "walker passphrase"),
            ("code", code),
        ]
    };
    let first: &'static str = Box::leak(first.into_boxed_str());
    let second: &'static str = Box::leak(second.into_boxed_str());
    if first != second {
        assert_eq!(b.post("/signup", &form(first)).await.status, 401);
    }
    assert_eq!(b.post("/signup", &form(second)).await.status, 200);
}

/// Accepts the invite behind `url` as a new account and signs it in.
async fn accept_new(srv: &TestServer, url: &str, handle: &str) -> Client {
    let path = url.strip_prefix(&srv.base).unwrap().to_owned();
    let mut b = Browser::new(srv);
    let p = b.get(&path).await;
    let email = format!("{handle}@example.com");
    let p = b
        .post(&path, &guest_join_form(&p.csrf(), handle, &email))
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    sign_in(srv, handle, "guest passphrase here")
        .await
        .client(srv)
        .await
}

fn members_path(c: &Client, conv: &str) -> String {
    c.wpath(&format!("/conversations/{conv}/members"))
}

async fn add_members(c: &Client, conv: &str, users: &[&str]) -> common::http::Resp {
    c.post_json(&members_path(c, conv), &json!({ "user_ids": users }))
        .await
}

#[tokio::test]
async fn a_single_guest_invite_accepted_by_an_existing_account_keeps_its_limits() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let l = new_ws(&a, "Labs").await;
    let one = l.create_channel("only-one", "channel", &[]).await;
    let two = l.create_channel("only-two", "channel", &[]).await;
    let token = invite_token(
        &l,
        json!({ "role": "guest", "guest_kind": "single", "conversations": [one.id] }),
    )
    .await;
    let c = srv.client("carol").await;
    c.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let cl = c.on(&l.ws);
    assert_eq!(names(&cl).await, vec!["only-one"]);
    add_members(&l, &two.id, &[&c.user_id])
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A guest invite with several conversations replaces the defaults too.
    let token = invite_token(
        &l,
        json!({ "role": "guest", "conversations": [one.id, two.id] }),
    )
    .await;
    let b = srv.client("bob").await;
    b.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    assert_eq!(names(&b.on(&l.ws)).await, vec!["only-one", "only-two"]);
}

#[tokio::test]
async fn an_invite_rechecks_its_conversations_when_it_is_accepted() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("invite_workspace", "members").await;
    // The inviter leaves the channel after making the invite.
    let proj = b.create_channel("proj-left", "channel", &[]).await;
    let t1 = invite_url(&b, json!({ "conversations": [proj.id] })).await;
    // A public channel the inviter keeps, which then turns private (the
    // inviter stays in it but the `invite` policy now says admins).
    let kept = b.create_channel("proj-kept", "channel", &[]).await;
    let t2 = invite_url(&b, json!({ "conversations": [kept.id] })).await;
    b.wpost(&format!("/conversations/{}/leave", proj.id), &json!({}))
        .await
        .expect(204);
    let g1 = accept_new(&srv, &t1, "invitee-one").await;
    assert!(
        !names(&g1).await.contains(&"proj-left".to_owned()),
        "{:?}",
        names(&g1).await
    );
    a.patch_conv(&kept.id, &json!({ "kind": "private" }))
        .await
        .expect(200);
    a.set_perm("invite", "admins").await;
    let g2 = accept_new(&srv, &t2, "invitee-two").await;
    assert!(
        !names(&g2).await.contains(&"proj-kept".to_owned()),
        "{:?}",
        names(&g2).await
    );
}

#[tokio::test]
async fn a_member_resends_only_their_own_invite_and_the_lifetime_is_kept() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    a.set_perm("invite_workspace", "members").await;
    let theirs = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({ "email": "x@example.org", "expires_in_s": 3600 }),
        )
        .await
        .expect(201)
        .json();
    let mine = c
        .post_json(
            &c.wpath("/admin/invites"),
            &json!({ "email": "y@example.org", "expires_in_s": 3600 }),
        )
        .await
        .expect(201)
        .json();
    let path = |i: &Value| format!("/v1/admin/invites/{}/resend", i["id"].as_str().unwrap());
    c.post_json(&path(&theirs), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    srv.advance(&clk, 100);
    let r = c.post_json(&path(&mine), &json!({})).await;
    r.expect(200);
    let (before, after) = (
        mine["expires"].as_u64().unwrap(),
        r.json()["expires"].as_u64().unwrap(),
    );
    // One hour from the resend, not the organisation's seven days.
    assert_eq!(after - before, 100 * SEC, "{before} {after}");
    // An admin resends anyone's.
    srv.advance(&clk, 120);
    a.post_json(&path(&mine), &json!({})).await.expect(200);
}

#[tokio::test]
async fn a_resent_invite_keeps_its_lifetime_and_never_revives() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let made = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({ "email": "x@example.org", "expires_in_s": 3600 }),
        )
        .await
        .expect(201)
        .json();
    let created = made["created"].as_u64().unwrap();
    let path = format!("/v1/admin/invites/{}/resend", made["id"].as_str().unwrap());
    let mut elapsed = 0;
    for _ in 0..3 {
        srv.advance(&clk, 3000);
        elapsed += 3000;
        let r = a.post_json(&path, &json!({})).await;
        r.expect(200);
        assert_eq!(
            r.json()["expires"].as_u64().unwrap(),
            created + (elapsed + 3600) * SEC,
            "the lifetime stays one hour after {elapsed} s"
        );
    }
    // Past its end it stays gone, even for an admin.
    srv.advance(&clk, 4000);
    a.post_json(&path, &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
}
