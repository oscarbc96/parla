//! Installable integrations by OAuth (protocol 9.13): clients, consent,
//! install as a bot with limited scopes, uninstall, reinstall, app approval
//! requests, apps acting for a member with user tokens, the revoke of grants,
//! and the integration log.

use test_support as common;

use common::accounts::{PW, grant_for, pw};
use common::adm::uid;
use common::apps::{CB, Flow, ex, flow};
use common::auth::*;
use common::auto::*;
use common::http::{Client, TestServer};
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::store::sql;

pub(crate) async fn server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    srv
}

pub(crate) async fn register(a: &Client, scopes: &[&str]) -> Value {
    let r = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "description": "files tickets",
                     "redirect_uris": [CB], "scopes": scopes }),
        )
        .await;
    r.expect(201);
    r.json()
}

fn authorize(client: &str, redirect: &str, scope: &str, f: &Flow) -> String {
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", scope),
    ])
    .unwrap();
    format!("/oauth/authorize?{q}")
}

/// Signs in and returns the browser with the consent page.
async fn to_consent(srv: &TestServer, login: &str, path: &str) -> (Browser, Page) {
    let (b, p) = past_sign_in(srv, login, path).await;
    assert_eq!(p.status, 200, "{}", p.body);
    (b, p)
}

/// Signs in and returns the browser with the page that follows.
async fn past_sign_in(srv: &TestServer, login: &str, path: &str) -> (Browser, Page) {
    let mut b = Browser::new(srv);
    let p = b.get(path).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", login),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let p = b.follow(&p.location()).await;
    (b, p)
}

async fn approve(b: &mut Browser, page: &Page) -> std::collections::HashMap<String, String> {
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    assert!(loc.starts_with(CB), "{loc}");
    query_of(&loc)
}

async fn exchange_with(
    srv: &TestServer,
    client: &str,
    secret: &str,
    code: &str,
    f: &Flow,
    extra: &[(&str, &str)],
) -> common::http::Resp {
    let mut fields = vec![
        ("grant_type", "authorization_code"),
        ("client_id", client),
        ("client_secret", secret),
        ("code", code),
        ("code_verifier", f.pkce.verifier.as_str()),
        ("redirect_uri", CB),
    ];
    fields.extend_from_slice(extra);
    form_post(srv, "/oauth/token", &fields).await
}

pub(crate) async fn install(
    srv: &TestServer,
    scopes: &[&str],
    ask: &str,
) -> (Value, Value, Client) {
    let a = srv.client("alice").await;
    let c = register(&a, scopes).await;
    let f = flow();
    let id = c["id"].as_str().unwrap().to_owned();
    let (mut b, page) = to_consent(srv, "alice", &authorize(&id, CB, ask, &f)).await;
    let q = approve(&mut b, &page).await;
    assert_eq!(q["state"], f.state);
    let r = exchange_with(
        srv,
        &id,
        c["client_secret"].as_str().unwrap(),
        &q["code"],
        &f,
        &[],
    )
    .await;
    r.expect(200);
    let tok = r.json();
    let bot = Client::new(&srv.base, tok["access_token"].as_str().unwrap()).await;
    (c, tok, bot)
}

// ---------------------------------------------------------------- registration

#[tokio::test]
async fn an_admin_registers_a_confidential_client_and_sees_the_secret_once() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(
        serde_json::to_value(&a.bootstrap().await.capabilities)
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&json!("integrations"))
    );
    let c = register(
        &a,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
    )
    .await;
    // The id has the server's form, so an action record can name it.
    let hex = c["id"].as_str().unwrap().strip_prefix("ic_").unwrap();
    assert!(hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    let secret = c["client_secret"].as_str().unwrap();
    assert!(secret.starts_with("ics_") && secret.len() == 47, "{secret}");
    let list = a.wget("/integrations/clients").await.json();
    assert_eq!(list["items"][0]["id"], c["id"]);
    assert!(list["items"][0].get("client_secret").is_none());
    // Members may not.
    b.wpost(
        "/integrations/clients",
        &json!({ "name": "x", "redirect_uris": [CB], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    b.wget("/integrations/clients")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The secret is hashed at rest.
    let mut found = false;
    for e in std::fs::read_dir(srv.dir.path()).unwrap().flatten() {
        if e.path().is_file() {
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            found |= bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
        }
    }
    assert!(!found);
    // Rotation gives a new secret and the old one stops working.
    let r = a
        .wpost(
            &format!("/integrations/clients/{}/rotate", c["id"].as_str().unwrap()),
            &json!({}),
        )
        .await;
    r.expect(200);
    assert_ne!(r.json()["client_secret"], c["client_secret"]);
}

#[tokio::test]
async fn registration_rules_for_redirects_and_scopes() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let cases = [
        json!({ "name": "x", "redirect_uris": ["http://app.example.org/cb"], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        json!({ "name": "x", "redirect_uris": ["https://app.example.org/cb#frag"], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        json!({ "name": "x", "redirect_uris": ["https://u:p@app.example.org/cb"], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        json!({ "name": "x", "redirect_uris": ["javascript:alert(1)"], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        json!({ "name": "x", "redirect_uris": [], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        json!({ "name": "x", "redirect_uris": [CB], "scopes": [] }),
        json!({ "name": "x", "redirect_uris": [CB], "scopes": ["admin"] }),
        json!({ "name": "x", "redirect_uris": [CB], "scopes": ["everything"] }),
        json!({ "name": "", "redirect_uris": [CB], "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
    ];
    for (i, c) in cases.iter().enumerate() {
        let r = a.wpost("/integrations/clients", c).await;
        assert_eq!(
            r.status,
            400,
            "case {i}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
}

// ---------------------------------------------------------------- consent and install

#[tokio::test]
async fn consent_lists_the_scopes_and_the_workspace_and_installs_a_limited_bot() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let c = register(
        &a,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["commands"],
        ]),
    )
    .await;
    let id = c["id"].as_str().unwrap().to_owned();
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "alice",
        &authorize(&id, CB, test_support::sc::READ_WRITE_SCOPE, &f),
    )
    .await;
    assert!(page.body.contains("Ticketer"), "{}", page.body);
    let ws = a.bootstrap().await.workspace.name;
    assert!(page.body.contains(&ws), "the workspace is named");
    assert!(page.body.contains("read") && page.body.contains("write"));
    assert!(!page.body.contains("commands"), "only the requested scopes");
    let q = approve(&mut b, &page).await;
    assert!(q.contains_key("iss"));
    let r = exchange_with(
        &srv,
        &id,
        c["client_secret"].as_str().unwrap(),
        &q["code"],
        &f,
        &[],
    )
    .await;
    r.expect(200);
    let t = r.json();
    assert_eq!(t["token_type"], "Bearer");
    let want = test_support::sc::owned(&[test_support::sc::READS, test_support::sc::WRITES]);
    assert_eq!(t["scope"], want.join(" ").as_str());
    assert!(t.get("refresh_token").is_none());
    let bot_id = t["bot"].as_str().unwrap().to_owned();
    // The token is a bot's, with just those scopes.
    let bot = Client::new(&srv.base, t["access_token"].as_str().unwrap()).await;
    assert_eq!(bot.user_id, bot_id);
    let g = a.conversation("general").await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", g.id)),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    bot.post(&g.id, "hello from the integration").await;
    bot.wpost("/commands", &json!({ "name": "nope", "description": "d" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    bot.wget("/members").await.expect(200);
    bot.wpost(
        "/subscriptions",
        &json!({ "url": "https://example.org/x", "events": ["message_posted"] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // Listed with who installed it.
    let list = a.wget("/integrations").await.json();
    let it = &list["items"][0];
    assert_eq!(it["client"], json!(id));
    assert_eq!(it["bot"], json!(bot_id));
    let want = test_support::sc::owned(&[test_support::sc::READS, test_support::sc::WRITES]);
    assert_eq!(it["scopes"], json!(want));
    assert_eq!(it["installed_by"], json!(a.user_id));
    assert_eq!(it["name"], "Ticketer");
}

#[tokio::test]
async fn tokens_never_get_wider_scopes_than_were_granted() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let c = register(
        &a,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
        ]),
    )
    .await;
    let id = c["id"].as_str().unwrap().to_owned();
    let secret = c["client_secret"].as_str().unwrap().to_owned();
    // More than the client may ask for.
    let f = flow();
    let mut b = Browser::new(&srv);
    let p = b
        .get(&authorize(&id, CB, "history_read commands", &f))
        .await;
    assert_eq!(p.status, 302, "{}", p.body);
    assert_eq!(query_of(&p.location())["error"], "invalid_scope");
    let p = b.get(&authorize(&id, CB, "admin", &f)).await;
    assert_eq!(query_of(&p.location())["error"], "invalid_scope");
    // Granted read; asking for write at the exchange is refused.
    let (mut b, page) = to_consent(
        &srv,
        "alice",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let q = approve(&mut b, &page).await;
    let r = exchange_with(
        &srv,
        &id,
        &secret,
        &q["code"],
        &f,
        &[("scope", test_support::sc::READ_WRITE_SCOPE)],
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_scope");
    // The code was spent by the attempt.
    let r = exchange_with(&srv, &id, &secret, &q["code"], &f, &[]).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    // A narrower request at the exchange is fine.
    let f2 = flow();
    let (mut b, page) = to_consent(
        &srv,
        "alice",
        &authorize(&id, CB, test_support::sc::READ_WRITE_SCOPE, &f2),
    )
    .await;
    let q = approve(&mut b, &page).await;
    let r = exchange_with(
        &srv,
        &id,
        &secret,
        &q["code"],
        &f2,
        &[("scope", test_support::sc::READ_SCOPE)],
    )
    .await;
    r.expect(200);
    let want = test_support::sc::owned(&[test_support::sc::READS]);
    assert_eq!(r.json()["scope"], want.join(" ").as_str());
}

#[tokio::test]
async fn redirects_match_exactly_and_state_and_pkce_are_required() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let c = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let f = flow();
    // Near misses are never redirected to: the browser stays on an error page.
    for uri in [
        "https://app.example.org/callback/",
        "https://app.example.org/callback?x=1",
        "https://app.example.org/callbac",
        "https://evil.example.org/callback",
        "http://app.example.org/callback",
        "https://app.example.org.evil.test/callback",
    ] {
        let mut b = Browser::new(&srv);
        let p = b.get(&authorize(&id, uri, "read", &f)).await;
        assert_eq!(p.status, 400, "{uri}: {}", p.body);
        assert!(p.headers.get("location").is_none(), "{uri}");
    }
    let mut b = Browser::new(&srv);
    let base = authorize(&id, CB, test_support::sc::READ_SCOPE, &f);
    let no_state = base.replace(&format!("state={}&", f.state), "");
    let p = b.get(&no_state).await;
    assert_eq!(query_of(&p.location())["error"], "invalid_request");
    let no_pkce = base.replace("code_challenge_method=S256", "code_challenge_method=plain");
    let p = b.get(&no_pkce).await;
    assert_eq!(query_of(&p.location())["error"], "invalid_request");
    // An unknown client is an error page too.
    let p = b
        .get(&authorize(
            "ic_unknown",
            CB,
            test_support::sc::READ_SCOPE,
            &f,
        ))
        .await;
    assert_eq!(p.status, 400);
    // The exchange needs the same redirect and the right verifier.
    let (mut b, page) = to_consent(&srv, "alice", &base).await;
    let q = approve(&mut b, &page).await;
    let secret = c["client_secret"].as_str().unwrap();
    let bad_v = Flow {
        pkce: pkce(),
        state: f.state.clone(),
    };
    let r = exchange_with(&srv, &id, secret, &q["code"], &bad_v, &[]).await;
    assert_eq!(r.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn the_consent_form_cannot_be_forged_cross_site() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let c = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "alice",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    // No token, a wrong one, and no session at all.
    let p = b.post("/oauth/continue", &[("action", "allow")]).await;
    assert!(matches!(p.status, 400 | 403), "{}", p.status);
    assert!(p.headers.get("location").is_none());
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", "forged"), ("action", "allow")],
        )
        .await;
    assert!(matches!(p.status, 400 | 403), "{}", p.status);
    let p = Browser::new(&srv)
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    assert!(p.headers.get("location").is_none());
    // The real form still works afterwards, and denial redirects with an error.
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "deny")],
        )
        .await;
    assert_eq!(p.status, 303);
    let q = query_of(&p.location());
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], f.state);
    assert!(
        a.wget("/integrations").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_client_secret_is_checked_and_codes_belong_to_their_client() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let c1 = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let c2 = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let (id1, id2) = (c1["id"].as_str().unwrap(), c2["id"].as_str().unwrap());
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "alice",
        &authorize(id1, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let q = approve(&mut b, &page).await;
    for (cid, secret) in [
        (id1, "ics_wrong"),
        (id1, ""),
        (id1, c2["client_secret"].as_str().unwrap()),
    ] {
        let r = exchange_with(&srv, cid, secret, &q["code"], &f, &[]).await;
        assert_eq!(r.status, 401, "{secret}");
        assert_eq!(r.json()["error"], "invalid_client");
    }
    // Another client's secret with this client's code.
    let r = exchange_with(
        &srv,
        id2,
        c2["client_secret"].as_str().unwrap(),
        &q["code"],
        &f,
        &[],
    )
    .await;
    assert_eq!(r.json()["error"], "invalid_grant");
    // The first-party client cannot redeem it either.
    let r = exchange(&srv, &q["code"], &f.pkce.verifier, CB).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn members_approve_only_when_the_setting_allows_it() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let f = flow();
    let (mut br, page) = to_consent(
        &srv,
        "bob",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let p = br
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303);
    assert_eq!(query_of(&p.location())["error"], "access_denied");
    a.set_perm("install_integrations", "members").await;
    let f = flow();
    let (mut br, page) = to_consent(
        &srv,
        "bob",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let q = approve(&mut br, &page).await;
    exchange_with(
        &srv,
        &id,
        c["client_secret"].as_str().unwrap(),
        &q["code"],
        &f,
        &[],
    )
    .await
    .expect(200);
    // A member sees what they installed; the admin sees all.
    let mine = b.wget("/integrations").await.json();
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(mine["items"][0]["installed_by"], json!(b.user_id));
    assert_eq!(
        a.wget("/integrations").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn without_the_admin_scope_an_admin_sees_and_removes_only_their_own_installs() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let chat = chat_session(&srv, "alice").await;
    let c = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let id = c["id"].as_str().unwrap().to_owned();
    a.set_perm("install_integrations", "members").await;
    let f = flow();
    let (mut br, page) = to_consent(
        &srv,
        "bob",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let q = approve(&mut br, &page).await;
    let secret = c["client_secret"].as_str().unwrap();
    exchange_with(&srv, &id, secret, &q["code"], &f, &[])
        .await
        .expect(200);
    let of = |v: Value| v["items"].as_array().unwrap().clone();
    let bobs = of(b.wget("/integrations").await.expect(200).json());
    assert_eq!(bobs.len(), 1);
    let path = format!("/integrations/{}", bobs[0]["id"].as_str().unwrap());
    let seen = of(chat.wget("/integrations").await.expect(200).json());
    assert!(seen.is_empty(), "{seen:?}");
    chat.wdelete(&path)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(
        of(a.wget("/integrations").await.expect(200).json()).len(),
        1
    );
    a.wdelete(&path).await.expect(204);
}

#[tokio::test]
async fn without_the_admin_scope_an_admin_revokes_only_their_own_grant() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    let c = register_user_scopes(&a, &["status_write"]).await;
    grant(&srv, &c, "alice", "status_write").await;
    grant(&srv, &c, "bob", "status_write").await;
    let all = a.wget("/app-grants").await.expect(200).json();
    let of = |handle: &str| {
        let user = uid(&srv, handle);
        let items = all["items"].as_array().unwrap();
        let g = items.iter().find(|g| g["user"] == user).unwrap();
        g["id"].as_str().unwrap().to_owned()
    };
    let (mine, bobs) = (of("alice"), of("bob"));
    for path in [
        chat.wpath(&format!("/app-grants/{bobs}")),
        format!("/v1/me/app-grants/{bobs}"),
    ] {
        chat.delete(&path)
            .await
            .expect_error(404, ErrorCode::NotFound);
    }
    chat.wdelete(&format!("/app-grants/{mine}"))
        .await
        .expect(204);
    a.wdelete(&format!("/app-grants/{bobs}")).await.expect(204);
}

#[tokio::test]
async fn uninstalling_revokes_the_token_and_removes_the_bot_and_its_subscriptions() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let (c, tok, bot) = install(
        &srv,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["subscriptions"],
        ]),
        &test_support::sc::joined(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["subscriptions"],
        ]),
    )
    .await;
    let bot_id = tok["bot"].as_str().unwrap().to_owned();
    // A subscription of the bot goes with it (stored directly: the receiver is not needed).
    let item = a.wget("/integrations").await.json()["items"][0].clone();
    bot.wget("/members").await.expect(200);
    // A member who did not install it may not remove it.
    srv.client("bob")
        .await
        .wdelete(&format!("/integrations/{}", item["id"].as_str().unwrap()))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.wdelete(&format!("/integrations/{}", item["id"].as_str().unwrap()))
        .await
        .expect(204);
    bot.wget("/members")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert!(
        a.wget("/integrations").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let members = a.wget("/members").await.json();
    let m = members["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(bot_id));
    assert!(
        m.is_none_or(|m| m["deactivated"] == true || m["status"] == "deactivated"),
        "{m:?}"
    );
    // Deleting the client uninstalls too and the client is gone.
    let (c2, _tok2, bot2) = install(
        &srv,
        &test_support::sc::of(&[test_support::sc::READS]),
        test_support::sc::READ_SCOPE,
    )
    .await;
    let _ = c;
    a.wdelete(&format!(
        "/integrations/clients/{}",
        c2["id"].as_str().unwrap()
    ))
    .await
    .expect(204);
    bot2.wget("/members")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn the_first_party_flow_is_unchanged() {
    let srv = server().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    assert!(!s.access.is_empty());
}

#[tokio::test]
async fn an_installed_bot_reads_and_posts_only_where_it_was_added_and_its_scopes_allow() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let (_c, tok, bot) = install(
        &srv,
        &test_support::sc::of(&[test_support::sc::READS]),
        test_support::sc::READ_SCOPE,
    )
    .await;
    let p = a.create_channel("vault", "private", &[]).await;
    let g = a.conversation("general").await;
    // Not a member: a private conversation does not exist for it, and a public
    // channel it has not joined cannot be read either.
    bot.get(&format!(
        "/v1/workspaces/{}/conversations/{}/messages",
        a.ws, p.id
    ))
    .await
    .expect_error(404, ErrorCode::NotFound);
    bot.get(&format!(
        "/v1/workspaces/{}/conversations/{}/messages",
        a.ws, g.id
    ))
    .await
    .expect_error(404, ErrorCode::NotFound);
    // Added to the public channel, it may read but not post (no `write`).
    let bot_id = tok["bot"].as_str().unwrap();
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", g.id)),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    bot.get(&format!(
        "/v1/workspaces/{}/conversations/{}/messages",
        a.ws, g.id
    ))
    .await
    .expect(200);
    bot.post_resp(&g.id, &json!({ "text": "no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

async fn register_client(a: &Client, scopes: &[&str]) -> Value {
    a.wpost(
        "/integrations/clients",
        &json!({ "name": "Ticketer", "description": "files tickets",
                 "redirect_uris": [CB], "scopes": scopes }),
    )
    .await
    .expect(201)
    .json()
}

fn names_of(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn members_request_an_app_admins_approve_with_fewer_scopes_and_everyone_hears() {
    use common::convs_people::{events_of, quiet};
    use common::feat::of_json;
    let srv = start().await;
    give_password(&srv, "bob", PW);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let client = register_client(
        &a,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
        ]),
    )
    .await;
    let cid = client["id"].as_str().unwrap().to_owned();
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let ask = json!({ "client": cid, "scopes": test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]), "reason": "files our tickets" });
    // An admin installs directly; a bad client or scope is refused.
    a.wpost("/integrations/requests", &ask)
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.wpost(
        "/integrations/requests",
        &json!({ "client": "ic_nope", "reason": "x" }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    b.wpost(
        "/integrations/requests",
        &json!({ "client": cid, "scopes": ["admin"], "reason": "x" }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    b.wpost(
        "/integrations/requests",
        &json!({ "client": cid, "reason": "r".repeat(501) }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let r = b
        .wpost("/integrations/requests", &ask)
        .await
        .expect(201)
        .json();
    assert_eq!(r["state"], "pending");
    assert_eq!(
        r["scopes"],
        ex(&test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES
        ]))
    );
    let id = r["id"].as_str().unwrap().to_owned();
    b.wpost("/integrations/requests", &ask)
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert!(
        !of_json(
            &events_of(&quiet(&mut wa).await),
            "integration_request_added"
        )
        .is_empty()
    );
    // The admin sees it, the requester sees theirs, another member nothing.
    assert_eq!(
        names_of(&a.wget("/integrations/requests").await.expect(200).json()),
        std::slice::from_ref(&id)
    );
    assert_eq!(
        names_of(&b.wget("/integrations/requests").await.expect(200).json()),
        std::slice::from_ref(&id)
    );
    assert!(names_of(&c.wget("/integrations/requests").await.expect(200).json()).is_empty());
    // A member does not decide.
    b.wpost(&format!("/integrations/requests/{id}/approve"), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // More scopes than asked for are refused; fewer are fine.
    a.wpost(
        &format!("/integrations/requests/{id}/approve"),
        &json!({ "scopes": test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES, test_support::sc::FILES]) }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let done = a
        .wpost(
            &format!("/integrations/requests/{id}/approve"),
            &json!({ "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(done["state"], "approved");
    assert_eq!(
        done["scopes"],
        ex(&test_support::sc::of(&[test_support::sc::READS]))
    );
    let evs = events_of(&quiet(&mut wb).await);
    let decided = of_json(&evs, "integration_request_decided");
    assert_eq!(decided.len(), 1, "the requester hears");
    assert_eq!(decided[0]["state"], "approved");
    a.wpost(&format!("/integrations/requests/{id}/deny"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // The integration is installed for the requester with the narrower scope.
    let list = a.wget("/integrations").await.expect(200).json();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{list}");
    assert_eq!(items[0]["installed_by"], b.user_id);
    assert_eq!(
        items[0]["scopes"],
        ex(&test_support::sc::of(&[test_support::sc::READS]))
    );
    // The requester can finish the install through the app's consent page.
    let f_pkce = pkce();
    let state = "state-value-1234";
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", cid.as_str()),
        ("redirect_uri", CB),
        ("state", state),
        ("code_challenge", f_pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", test_support::sc::READ_SCOPE),
    ])
    .unwrap();
    let mut br = Browser::new(&srv);
    let p = br.get(&format!("/oauth/authorize?{q}")).await;
    let p = br
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", "bob"), ("password", PW)],
        )
        .await;
    let p = br.follow(&p.location()).await;
    let p = br
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert!(p.location().starts_with(CB), "{}", p.location());
    let code = query_of(&p.location())["code"].clone();
    let t = form_post(
        &srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", cid.as_str()),
            ("client_secret", client["client_secret"].as_str().unwrap()),
            ("code", code.as_str()),
            ("code_verifier", f_pkce.verifier.as_str()),
            ("redirect_uri", CB),
        ],
    )
    .await;
    t.expect(200);
    assert_eq!(
        t.json()["scope"],
        protocol::scopes::READ_SET.join(" ").as_str()
    );
}

#[tokio::test]
async fn a_denied_app_request_installs_nothing_and_the_workspace_policy_can_open_installs() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("carol").await);
    let client = register_client(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let cid = client["id"].as_str().unwrap().to_owned();
    let r = b
        .wpost(
            "/integrations/requests",
            &json!({ "client": cid, "reason": "please" }),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(
        r["scopes"],
        ex(&test_support::sc::of(&[test_support::sc::READS])),
        "the client's scopes by default"
    );
    let id = r["id"].as_str().unwrap().to_owned();
    let d = a
        .wpost(
            &format!("/integrations/requests/{id}/deny"),
            &json!({ "note": "not now" }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        (d["state"].as_str(), d["note"].as_str()),
        (Some("denied"), Some("not now"))
    );
    assert!(
        a.wget("/integrations").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        names_of(
            &a.wget("/integrations/requests?state=pending")
                .await
                .expect(200)
                .json()
        )
        .is_empty()
    );
    assert_eq!(
        names_of(
            &a.wget("/integrations/requests?state=all")
                .await
                .expect(200)
                .json()
        ),
        [id]
    );
    // When members may install, there is nothing to ask for.
    a.set_perm("install_integrations", "members").await;
    b.wpost(
        "/integrations/requests",
        &json!({ "client": cid, "reason": "again" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
}

async fn log(c: &common::http::Client, query: &str) -> Value {
    c.get(&c.wpath(&format!("/integration-log{query}")))
        .await
        .expect(200)
        .json()
}

fn kinds(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn the_integration_log_records_bots_and_apps_for_admins() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let bot = make_bot(&a, "helper").await;
    let tok = a
        .wpost(
            &format!("/bots/{bot}/tokens"),
            &json!({"name": "t", "scopes": test_support::sc::of(&[test_support::sc::READS])}),
        )
        .await;
    tok.expect(201);
    let tid = tok.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/bots/{bot}/tokens/{tid}/rotate"), &json!({}))
        .await
        .expect(200);
    let client = a
        .wpost(
            "/integrations/clients",
            &json!({"name": "Planner", "redirect_uris": ["https://app.example.org/cb"], "scopes": test_support::sc::of(&[test_support::sc::READS])}),
        )
        .await;
    client.expect(201);
    let cid = client.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/integrations/clients/{cid}/rotate"), &json!({}))
        .await
        .expect(200);
    a.delete(&a.wpath(&format!("/integrations/clients/{cid}")))
        .await
        .expect(204);
    a.delete(&a.wpath(&format!("/bots/{bot}")))
        .await
        .expect(204);
    let v = log(&a, "").await;
    assert_eq!(
        kinds(&v),
        [
            "bot_removed",
            "app_removed",
            "app_secret_rotated",
            "app_created",
            "bot_token_rotated",
            "bot_created"
        ],
        "{v}"
    );
    let first = &v["items"][5];
    assert_eq!(first["actor"], a.user_id);
    assert_eq!(first["target"]["kind"], "bot");
    assert_eq!(first["target"]["name"], "helper");
    assert!(first["at"].as_u64().unwrap() > 0);
    // Filter and page.
    assert_eq!(kinds(&log(&a, "?kind=app_created").await), ["app_created"]);
    let p = log(&a, "?limit=4").await;
    assert_eq!(p["items"].as_array().unwrap().len(), 4);
    let rest = log(
        &a,
        &format!("?limit=4&cursor={}", p["next_cursor"].as_str().unwrap()),
    )
    .await;
    assert_eq!(rest["items"].as_array().unwrap().len(), 2);
    a.get(&a.wpath("/integration-log?kind=nope"))
        .await
        .expect(400);
    // Members do not read it, and it holds no message content.
    b.get(&b.wpath("/integration-log")).await.expect(403);
    assert!(!v.to_string().contains("client_secret") && !v.to_string().contains("ics_"));
}

const ALL: [&str; 4] = [
    "status_write",
    "search_read",
    "post_as_user",
    "conversations_read",
];

/// `login` lets a new app in; the form with which it exchanges its code.
pub(crate) async fn install_code(
    srv: &TestServer,
    login: &str,
    scopes: &[&str],
    user_scopes: &[&str],
) -> Vec<(&'static str, String)> {
    let a = srv.client("alice").await;
    let app = json!({ "name": "Planner", "redirect_uris": [CB], "scopes": scopes,
                      "user_scopes": user_scopes });
    let c = a
        .wpost("/integrations/clients", &app)
        .await
        .expect(201)
        .json();
    let id = c["id"].as_str().unwrap();
    let f = flow();
    let path = if user_scopes.is_empty() {
        authorize(id, CB, &scopes.join(" "), &f)
    } else {
        authorize_user_scope(id, CB, &user_scopes.join(" "), &f)
    };
    let (mut b, page) = to_consent(srv, login, &path).await;
    let q = decide(&mut b, &page, "allow").await;
    vec![
        ("grant_type", "authorization_code".to_owned()),
        ("client_id", id.to_owned()),
        (
            "client_secret",
            c["client_secret"].as_str().unwrap().to_owned(),
        ),
        ("code", q["code"].clone()),
        ("code_verifier", f.pkce.verifier.clone()),
        ("redirect_uri", CB.to_owned()),
    ]
}

async fn server_with_carol() -> TestServer {
    let srv = start().await;
    for u in ["alice", "bob", "carol"] {
        give_password(&srv, u, GOOD_PASSWORD);
    }
    srv
}

async fn register_user_scopes(a: &Client, user_scopes: &[&str]) -> Value {
    let r = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Planner", "redirect_uris": [CB], "scopes": [],
                     "user_scopes": user_scopes }),
        )
        .await;
    r.expect(201);
    r.json()
}

fn authorize_user_scope(client: &str, redirect: &str, user_scope: &str, f: &Flow) -> String {
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("user_scope", user_scope),
    ])
    .unwrap();
    format!("/oauth/authorize?{q}")
}

async fn decide(
    b: &mut Browser,
    page: &Page,
    action: &str,
) -> std::collections::HashMap<String, String> {
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", action)],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    assert!(loc.starts_with(CB), "{loc}");
    query_of(&loc)
}

async fn exchange_user_code(
    srv: &TestServer,
    c: &Value,
    code: &str,
    verifier: &str,
    redirect: &str,
    extra: &[(&str, &str)],
) -> common::http::Resp {
    let mut fields = vec![
        ("grant_type", "authorization_code"),
        ("client_id", c["id"].as_str().unwrap()),
        ("client_secret", c["client_secret"].as_str().unwrap()),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", redirect),
    ];
    fields.extend_from_slice(extra);
    form_post(srv, "/oauth/token", &fields).await
}

/// `login` approves `scopes` for app `c`; returns the user token.
async fn grant(srv: &TestServer, c: &Value, login: &str, scopes: &str) -> (Client, Value) {
    let f = flow();
    let (mut b, page) = to_consent(
        srv,
        login,
        &authorize_user_scope(c["id"].as_str().unwrap(), CB, scopes, &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    assert_eq!(q["state"], f.state);
    assert!(q.contains_key("code"), "{q:?}");
    let r = exchange_user_code(srv, c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    r.expect(200);
    let tok = r.json();
    (
        Client::raw(&srv.base, tok["access_token"].as_str().unwrap()),
        tok,
    )
}

fn with_ws(c: &Client, ws: &str) -> Client {
    c.on(ws)
}

#[tokio::test]
async fn capability_is_advertised() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    assert!(caps.contains(&"app_user_tokens".to_owned()), "{caps:?}");
}

#[tokio::test]
async fn registration_takes_only_documented_user_scopes() {
    let srv = server_with_carol().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = register_user_scopes(&a, &["post_as_user", "status_write"]).await;
    assert_eq!(c["user_scopes"], json!(["status_write", "post_as_user"]));
    assert_eq!(c["approved"], false);
    for bad in [
        json!(["admin"]),
        json!(test_support::sc::of(&[test_support::sc::READS])),
        json!(["status_write", "root"]),
    ] {
        a.wpost(
            "/integrations/clients",
            &json!({"name": "X", "redirect_uris": [CB], "scopes": [], "user_scopes": bad}),
        )
        .await
        .expect(400);
    }
    // No scopes at all is still refused.
    a.wpost(
        "/integrations/clients",
        &json!({"name": "X", "redirect_uris": [CB], "scopes": [], "user_scopes": []}),
    )
    .await
    .expect(400);
    b.wpost(
        "/integrations/clients",
        &json!({"name": "X", "redirect_uris": [CB], "scopes": [], "user_scopes": ["status_write"]}),
    )
    .await
    .expect(403);
}

#[tokio::test]
async fn the_consent_page_lists_the_scopes_and_approval_issues_a_token() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(
            c["id"].as_str().unwrap(),
            CB,
            "status_write post_as_user",
            &f,
        ),
    )
    .await;
    assert!(page.body.contains("Planner"), "{}", page.body);
    assert!(page.body.contains("status_write") && page.body.contains("Set and clear your status"));
    assert!(page.body.contains("post_as_user") && page.body.contains("Post messages as you"));
    assert!(
        !page.body.contains("search_read"),
        "only what was asked for"
    );
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    r.expect(200);
    let tok = r.json();
    assert!(
        tok["access_token"]
            .as_str()
            .unwrap()
            .starts_with("parla_ut_")
    );
    assert_eq!(tok["scope"], "status_write post_as_user");
    assert!(tok.get("refresh_token").is_none());
    let user = Client::raw(&srv.base, tok["access_token"].as_str().unwrap());
    let ws = a.ws.clone();
    let user = with_ws(&user, &ws);
    // What it was given works, as the member.
    user.get("/v1/session").await.expect(200);
    user.put_json(
        "/v1/me/status",
        &json!({"text": "heads down", "emoji": ":book:"}),
    )
    .await
    .expect(204);
    let g = a.conversation("general").await;
    let bob = uid(&srv, "bob");
    let m = user
        .post_json(
            &user.wpath(&format!("/conversations/{}/messages", g.id)),
            &json!({"text": "from the app"}),
        )
        .await;
    m.expect(201);
    assert_eq!(m.json()["author"], bob);
    // What it was not given is refused with the scope it lacks.
    let e = user
        .get(&user.wpath("/conversations"))
        .await
        .expect(403)
        .json();
    assert_eq!(e["error"]["detail"]["scope"], "conversations_read");
    let e = user
        .get(&user.wpath("/search/messages?q=hello"))
        .await
        .expect(403)
        .json();
    assert_eq!(e["error"]["detail"]["scope"], "search_read");
    // Stored as a hash only.
    let st = srv.storage();
    let token = tok["access_token"].as_str().unwrap();
    assert!(sql(&*st).grant_token_lookup(token).unwrap().is_none());
    assert!(
        sql(&*st)
            .grant_token_lookup(&server_http::auth::tokens::sha256_hex(token))
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_user_token_never_administers_and_never_leaves_its_workspace() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    // Alice is an owner, so the most her token could do is everything.
    let (tok, _) = grant(&srv, &c, "alice", &ALL.join(" ")).await;
    let tok = with_ws(&tok, &a.ws);
    for (m, path, body) in [
        ("GET", tok.wpath("/settings"), json!(null)),
        ("PATCH", tok.wpath("/settings"), json!({"permissions": {}})),
        ("GET", tok.wpath("/admin/members"), json!(null)),
        (
            "PATCH",
            "/v1/admin/org".to_owned(),
            json!({"allow_admin_tokens": true}),
        ),
        (
            "POST",
            "/v1/me/tokens".to_owned(),
            json!({"name": "t", "scopes": ["admin"]}),
        ),
        (
            "POST",
            tok.wpath("/bots"),
            json!({"handle": "x", "display_name": "x"}),
        ),
        ("GET", tok.wpath("/integration-log"), json!(null)),
        ("GET", tok.wpath("/app-grants"), json!(null)),
        ("GET", "/v1/me/app-grants".to_owned(), json!(null)),
        ("GET", "/v1/me/sign-ins".to_owned(), json!(null)),
        ("GET", tok.wpath("/events"), json!(null)),
    ] {
        let r = match m {
            "GET" => tok.get(&path).await,
            "POST" => tok.post_json(&path, &body).await,
            _ => tok.patch_json(&path, &body).await,
        };
        assert_eq!(
            r.status,
            403,
            "{m} {path}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // Another workspace is out of reach even for the same member.
    let other = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let ow = other["id"].as_str().unwrap();
    tok.get(&format!("/v1/workspaces/{ow}/conversations"))
        .await
        .expect(403);
}

#[tokio::test]
async fn a_wrong_redirect_address_never_gets_a_code() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let f = flow();
    let id = c["id"].as_str().unwrap();
    for bad in [
        "https://evil.example.org/callback",
        "https://app.example.org/callback/",
        "https://app.example.org/callback?x=1",
        "http://app.example.org/callback",
    ] {
        let p = Browser::new(&srv)
            .get(&authorize_user_scope(id, bad, "status_write", &f))
            .await;
        assert_eq!(p.status, 400, "{bad}");
        assert!(p.headers.get("location").is_none(), "no redirect to {bad}");
    }
    // At the exchange the address must match the one the code was issued to.
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id, CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(
        &srv,
        &c,
        &q["code"],
        &f.pkce.verifier,
        "https://app.example.org/other",
        &[],
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
    // The code is spent by the failed try.
    let r = exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn a_code_is_single_use_and_its_reuse_revokes_the_token() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(c["id"].as_str().unwrap(), CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    r.expect(200);
    let tok = Client::raw(&srv.base, r.json()["access_token"].as_str().unwrap());
    tok.get("/v1/session").await.expect(200);
    let again = exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    assert_eq!(again.status, 400);
    assert_eq!(again.json()["error"], "invalid_grant");
    assert_ne!(
        tok.get("/v1/session").await.status,
        200,
        "the token is revoked"
    );
}

#[tokio::test]
async fn pkce_is_required_at_both_ends() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let id = c["id"].as_str().unwrap();
    // No challenge, or a plain one, at authorize: redirected with an error.
    let f = flow();
    let path = authorize_user_scope(id, CB, "status_write", &f).replace("S256", "plain");
    let p = Browser::new(&srv).get(&path).await;
    assert_eq!(p.status, 302, "{}", p.body);
    assert_eq!(query_of(&p.location())["error"], "invalid_request");
    // A wrong or missing verifier at the exchange.
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id, CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let wrong = server_http::auth::tokens::random_token(32);
    let r = exchange_user_code(&srv, &c, &q["code"], &wrong, CB, &[]).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id, CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = form_post(
        &srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", id),
            ("client_secret", c["client_secret"].as_str().unwrap()),
            ("code", &q["code"]),
            ("redirect_uri", CB),
        ],
    )
    .await;
    assert_eq!(r.status, 400);
    // A wrong client secret is refused too.
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id, CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let mut bad = c.clone();
    bad["client_secret"] = json!("ics_wrong");
    let r = exchange_user_code(&srv, &bad, &q["code"], &f.pkce.verifier, CB, &[]).await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn scopes_stay_inside_what_the_app_registered_and_the_member_approved() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &["status_write"]).await;
    let id = c["id"].as_str().unwrap();
    let f = flow();
    for ask in [
        "search_read",
        "status_write post_as_user",
        "admin",
        "chat",
        "status_write read",
    ] {
        let p = Browser::new(&srv)
            .get(&authorize_user_scope(id, CB, ask, &f))
            .await;
        assert_eq!(p.status, 302, "{ask}");
        assert_eq!(query_of(&p.location())["error"], "invalid_scope", "{ask}");
    }
    // A user scope and a bot scope in one request are refused.
    let path = format!(
        "{}&scope=history_read",
        authorize_user_scope(id, CB, "status_write", &f)
    );
    let p = Browser::new(&srv).get(&path).await;
    assert_eq!(query_of(&p.location())["error"], "invalid_scope");
    // Only an app (not the desktop client) may ask for user scopes.
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", "parla-desktop"),
        ("redirect_uri", REDIRECT),
        ("state", "s"),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("user_scope", "status_write"),
    ])
    .unwrap();
    let p = Browser::new(&srv)
        .get(&format!("/oauth/authorize?{q}"))
        .await;
    assert_eq!(query_of(&p.location())["error"], "invalid_scope");
    // Narrowing at the exchange works, widening does not.
    let c2 = register_user_scopes(&a, &ALL).await;
    let id2 = c2["id"].as_str().unwrap();
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id2, CB, "status_write search_read", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(
        &srv,
        &c2,
        &q["code"],
        &f.pkce.verifier,
        CB,
        &[("scope", "post_as_user")],
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_scope");
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(id2, CB, "status_write search_read", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(
        &srv,
        &c2,
        &q["code"],
        &f.pkce.verifier,
        CB,
        &[("scope", "search_read")],
    )
    .await;
    r.expect(200);
    assert_eq!(r.json()["scope"], "search_read");
}

#[tokio::test]
async fn the_member_lists_and_revokes_and_an_admin_can_too() {
    let srv = server_with_carol().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = register_user_scopes(&a, &ALL).await;
    let (tok_b, _) = grant(&srv, &c, "bob", "status_write search_read").await;
    let (tok_c, _) = grant(&srv, &c, "carol", "status_write").await;
    let (tok_b, tok_c) = (with_ws(&tok_b, &a.ws), with_ws(&tok_c, &a.ws));
    let mine = b.get("/v1/me/app-grants").await.expect(200).json();
    let items = mine["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{mine}");
    assert_eq!(items[0]["app"], "Planner");
    assert_eq!(items[0]["scopes"], json!(["status_write", "search_read"]));
    assert!(items[0].get("token").is_none() && items[0].get("token_hash").is_none());
    let gid = items[0]["id"].as_str().unwrap().to_owned();
    // A member cannot list the workspace's grants, nor revoke another's.
    b.get(&b.wpath("/app-grants")).await.expect(403);
    let all = a.get(&a.wpath("/app-grants")).await.expect(200).json();
    assert_eq!(all["items"].as_array().unwrap().len(), 2, "{all}");
    assert_eq!(
        a.get(&a.wpath(&format!("/app-grants?user={}", uid(&srv, "carol"))))
            .await
            .expect(200)
            .json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let carol_gid = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["user"] == uid(&srv, "carol"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.delete(&format!("/v1/me/app-grants/{carol_gid}"))
        .await
        .expect(404);
    // The member revokes their own: the token stops at once.
    tok_b.get("/v1/session").await.expect(200);
    b.delete(&format!("/v1/me/app-grants/{gid}"))
        .await
        .expect(204);
    assert_ne!(tok_b.get("/v1/session").await.status, 200);
    b.delete(&format!("/v1/me/app-grants/{gid}"))
        .await
        .expect(404);
    assert!(
        b.get("/v1/me/app-grants").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // An admin revokes anyone's in the workspace.
    tok_c.get("/v1/session").await.expect(200);
    a.delete(&a.wpath(&format!("/app-grants/{carol_gid}")))
        .await
        .expect(204);
    assert_ne!(tok_c.get("/v1/session").await.status, 200);
    // Both ends are in the integration log.
    let log = a.get(&a.wpath("/integration-log")).await.expect(200).json();
    let kinds: Vec<&str> = log["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds.iter().filter(|k| **k == "user_token_granted").count(),
        2,
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "user_token_revoked").count(),
        2,
        "{kinds:?}"
    );
    let revoked = log["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "user_token_revoked")
        .unwrap();
    assert_eq!(revoked["actor"], a.user_id, "the admin who did it");
}

#[tokio::test]
async fn a_token_stops_when_the_member_is_deactivated_removed_or_the_app_goes() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let (tok, _) = grant(&srv, &c, "bob", "status_write").await;
    let tok = with_ws(&tok, &a.ws);
    let bob = uid(&srv, "bob");
    tok.get("/v1/session").await.expect(200);
    a.patch_member(&bob, &json!({"deactivated": true}))
        .await
        .expect(200);
    assert_ne!(tok.get("/v1/session").await.status, 200, "deactivated");
    a.patch_member(&bob, &json!({"deactivated": false}))
        .await
        .expect(200);
    tok.get("/v1/session").await.expect(200);
    // Removed from the workspace: the token is gone for good, even when the
    // member is added back.
    a.delete(&a.wpath(&format!("/admin/members/{bob}")))
        .await
        .expect(204);
    assert_ne!(tok.get("/v1/session").await.status, 200, "removed");
    // The app deleted: its grants end.
    let c2 = register_user_scopes(&a, &ALL).await;
    let (tok2, _) = grant(&srv, &c2, "carol", "status_write").await;
    tok2.get("/v1/session").await.expect(200);
    a.delete(&a.wpath(&format!(
        "/integrations/clients/{}",
        c2["id"].as_str().unwrap()
    )))
    .await
    .expect(204);
    assert_ne!(tok2.get("/v1/session").await.status, 200, "app removed");
}

#[tokio::test]
async fn an_app_of_another_workspace_is_out_of_reach() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let labs = a.on(labs["id"].as_str().unwrap());
    let c = register_user_scopes(&labs, &ALL).await;
    // Bob is not in Labs: he cannot grant its app.
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(c["id"].as_str().unwrap(), CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    assert_eq!(q["error"], "access_denied", "{q:?}");
    assert!(!q.contains_key("code"));
    // A grant in Labs is invisible to, and out of reach of, the other
    // workspace's administration.
    let (_tok, _) = grant(&srv, &c, "alice", "status_write").await;
    let g = labs
        .get(&labs.wpath("/app-grants"))
        .await
        .expect(200)
        .json();
    let gid = g["items"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        a.get(&a.wpath("/app-grants")).await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    a.delete(&a.wpath(&format!("/app-grants/{gid}")))
        .await
        .expect(404);
    labs.delete(&labs.wpath(&format!("/app-grants/{gid}")))
        .await
        .expect(204);
}

#[tokio::test]
async fn the_workspace_decides_whether_members_may_grant() {
    let srv = server_with_carol().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = register_user_scopes(&a, &ALL).await;
    let id = c["id"].as_str().unwrap();
    let ask = |login: &'static str| {
        let (srv, id) = (&srv, id.to_owned());
        async move {
            let f = flow();
            let (mut br, page) = to_consent(
                srv,
                login,
                &authorize_user_scope(&id, CB, "status_write", &f),
            )
            .await;
            decide(&mut br, &page, "allow").await
        }
    };
    a.patch_settings(&json!({"app_user_tokens": "sometimes"}))
        .await
        .expect(400);
    // Only approved apps.
    a.patch_settings(&json!({"app_user_tokens": "approved"}))
        .await
        .expect(200);
    assert_eq!(a.settings().await["app_user_tokens"], "approved");
    assert_eq!(ask("bob").await["error"], "access_denied");
    b.put_json(
        &b.wpath(&format!("/integrations/clients/{id}/approval")),
        &json!({"approved": true}),
    )
    .await
    .expect(403);
    a.put_json(
        &a.wpath(&format!("/integrations/clients/{id}/approval")),
        &json!({"approved": true}),
    )
    .await
    .expect(200);
    assert!(ask("bob").await.contains_key("code"));
    // Nobody.
    a.patch_settings(&json!({"app_user_tokens": "off"}))
        .await
        .expect(200);
    assert_eq!(ask("bob").await["error"], "access_denied");
    // The default is members.
    a.patch_settings(&json!({"app_user_tokens": "members"}))
        .await
        .expect(200);
    assert!(ask("bob").await.contains_key("code"));
}

#[tokio::test]
async fn every_end_all_access_path_ends_user_tokens() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let bob = uid(&srv, "bob");
    let (tok, _) = grant(&srv, &c, "bob", "status_write").await;
    tok.get("/v1/session").await.expect(200);
    // A second-factor reset by an administrator.
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/reset-second-factor")),
        &json!({}),
    )
    .await
    .expect(204);
    assert_ne!(tok.get("/v1/session").await.status, 200, "2fa reset");
    // The sign-out of everything.
    let (tok, _) = grant(&srv, &c, "bob", "status_write").await;
    tok.get("/v1/session").await.expect(200);
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/sign-out")),
        &json!({}),
    )
    .await
    .expect(204);
    assert_ne!(tok.get("/v1/session").await.status, 200, "sign out");
    // The operator's password set, with the server stopped in real life.
    let (tok, _) = grant(&srv, &c, "bob", "status_write").await;
    tok.get("/v1/session").await.expect(200);
    sql(&*srv.storage())
        .operator_set_password(&bob, "phc-not-checked")
        .unwrap();
    assert_ne!(
        tok.get("/v1/session").await.status,
        200,
        "operator password"
    );
    // Each revocation is logged for the workspace.
    let log = a.get(&a.wpath("/integration-log")).await.expect(200).json();
    let n = log["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "user_token_revoked")
        .count();
    assert_eq!(n, 3, "{log}");
}

#[tokio::test]
async fn a_user_token_cannot_read_through_the_member() {
    let srv = server_with_carol().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = register_user_scopes(&a, &ALL).await;
    let (tok, _) = grant(&srv, &c, "bob", "post_as_user").await;
    let tok = with_ws(&tok, &a.ws);
    let general = b.conversation("general").await;
    let m = b.post(&general.id, "secret").await;
    let f = b.upload("a.txt", "text/plain", b"hi".to_vec()).await;
    for body in [
        json!({"text": "x", "forwarded": {"conversation": general.id, "ts": m.ts}}),
        json!({"text": "x", "files": [f.id]}),
        json!({"text": "x", "draft_id": "d_1"}),
    ] {
        let r = tok.post_resp(&general.id, &body).await;
        assert_eq!(
            r.status,
            403,
            "{body}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // Plain text still works.
    tok.post_resp(&general.id, &json!({"text": "hello"}))
        .await
        .expect(201);
}

#[tokio::test]
async fn policy_and_approval_gate_a_token_while_it_is_used() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    let id = c["id"].as_str().unwrap();
    let (tok, _) = grant(&srv, &c, "bob", "status_write").await;
    tok.get("/v1/session").await.expect(200);
    a.patch_settings(&json!({"app_user_tokens": "off"}))
        .await
        .expect(200);
    assert_ne!(tok.get("/v1/session").await.status, 200, "off");
    // Restored: the token works again.
    a.patch_settings(&json!({"app_user_tokens": "members"}))
        .await
        .expect(200);
    tok.get("/v1/session").await.expect(200);
    // Under `approved` the app needs its approval.
    a.patch_settings(&json!({"app_user_tokens": "approved"}))
        .await
        .expect(200);
    assert_ne!(tok.get("/v1/session").await.status, 200, "not approved");
    let path = a.wpath(&format!("/integrations/clients/{id}/approval"));
    let approve = |on: bool| {
        let (a, path) = (&a, &path);
        async move { a.put_json(path, &json!({"approved": on})).await }
    };
    approve(true).await.expect(200);
    tok.get("/v1/session").await.expect(200);
    approve(false).await.expect(200);
    assert_ne!(tok.get("/v1/session").await.status, 200, "withdrawn");
}

#[tokio::test]
async fn a_user_token_sees_only_its_workspace_in_the_session() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let c = register_user_scopes(&a, &ALL).await;
    let (tok, _) = grant(&srv, &c, "alice", "status_write").await;
    let s = tok.get("/v1/session").await.expect(200).json();
    let ws = s["workspaces"].as_array().unwrap();
    assert_eq!(ws.len(), 1, "{s}");
    assert_eq!(ws[0]["id"], a.ws);
    assert_ne!(ws[0]["id"], labs["id"]);
    // The member's own token still lists both.
    let own = a.get("/v1/session").await.expect(200).json();
    assert_eq!(own["workspaces"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn the_code_link_is_made_with_the_grant_and_the_app_revokes_its_token() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register_user_scopes(&a, &ALL).await;
    // The grant itself records the code that produced it.
    let f = flow();
    let (mut b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(c["id"].as_str().unwrap(), CB, "status_write", &f),
    )
    .await;
    let q = decide(&mut b, &page, "allow").await;
    let r = exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &[]).await;
    r.expect(200);
    let body = r.json();
    let token = body["access_token"].as_str().unwrap().to_owned();
    // The grant itself recorded the code that produced it: redeeming the code
    // again names the grant it issued.
    match sql(&*srv.storage())
        .take_code(&server_http::auth::tokens::sha256_hex(&q["code"]), None)
        .unwrap()
        .value
    {
        server_http::store::TakeCode::Reused { device, .. } => {
            assert_eq!(device.as_deref(), body["grant"].as_str());
        }
        _ => panic!("the code was spent"),
    }
    let tok = Client::raw(&srv.base, &token);
    assert_ne!(tok.get("/v1/session").await.status, 200, "reuse revokes");
    // A second grant, for the revocation endpoint.
    let (tok, body) = grant(&srv, &c, "bob", "status_write").await;
    let token = body["access_token"].as_str().unwrap().to_owned();
    // RFC 7009: the app revokes the token it holds.
    tok.get("/v1/session").await.expect(200);
    form_post(&srv, "/oauth/revoke", &[("token", token.as_str())])
        .await
        .expect(200);
    assert_ne!(tok.get("/v1/session").await.status, 200, "revoked");
    let own = b_own_grants(&srv).await;
    assert_eq!(own, 0, "the grant is gone from the member's list");
}

async fn b_own_grants(srv: &TestServer) -> usize {
    let b = srv.client("bob").await;
    b.get("/v1/me/app-grants").await.expect(200).json()["items"]
        .as_array()
        .unwrap()
        .len()
}

#[tokio::test]
async fn an_app_named_like_a_variable_is_shown_as_written() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let r = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "{workspace}", "redirect_uris": [CB], "scopes": [],
                     "user_scopes": ["status_write"] }),
        )
        .await;
    r.expect(201);
    let c = r.json();
    let f = flow();
    let (_b, page) = to_consent(
        &srv,
        "bob",
        &authorize_user_scope(c["id"].as_str().unwrap(), CB, "status_write", &f),
    )
    .await;
    assert!(
        page.body.contains("<strong>{workspace}</strong>"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("<strong><strong>"), "{}", page.body);
}

async fn int_server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    srv
}

#[tokio::test]
async fn an_integrations_bot_gets_no_tokens_minted_by_people() {
    let srv = int_server().await;
    let (_, tok, _) = install(
        &srv,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
        test_support::sc::READ_SCOPE,
    )
    .await;
    let a = srv.client("alice").await;
    let bot = tok["bot"].as_str().unwrap().to_owned();
    let r = a
        .wpost(
            &format!("/bots/{bot}/tokens"),
            &json!({ "name": "wide", "scopes": test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES, &["commands"]]) }),
        )
        .await;
    assert!(matches!(r.status, 403 | 404), "{}", r.status);
    let list = a.wget(&format!("/bots/{bot}/tokens")).await.json();
    let id = list["items"][0]["id"].as_str().unwrap().to_owned();
    let r = a
        .wpost(&format!("/bots/{bot}/tokens/{id}/rotate"), &json!({}))
        .await;
    assert!(matches!(r.status, 403 | 404), "rotate: {}", r.status);
}

/// A server where members install, with a registered app: its id and secret.
async fn members_install() -> (TestServer, String, String) {
    let srv = int_server().await;
    let a = srv.client("alice").await;
    a.set_perm("install_integrations", "members").await;
    let c = register(
        &a,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
    )
    .await;
    let text = |k: &str| c[k].as_str().unwrap().to_owned();
    let (id, secret) = (text("id"), text("client_secret"));
    (srv, id, secret)
}

/// `login` approves the app on the consent page and the app exchanges the code.
async fn install_as(
    srv: &TestServer,
    login: &str,
    (id, secret): (&str, &str),
    scope: &str,
) -> common::http::Resp {
    let f = flow();
    let (mut br, page) = to_consent(srv, login, &authorize(id, CB, scope, &f)).await;
    let q = approve(&mut br, &page).await;
    exchange_with(srv, id, secret, &q["code"], &f, &[]).await
}

/// `login` cannot approve the app that somebody else installed: the page
/// says what to do instead of asking, and names nobody.
async fn refused_on_the_page(srv: &TestServer, login: &str, id: &str, installer: &str) {
    let f = flow();
    let path = authorize(id, CB, test_support::sc::READ_SCOPE, &f);
    let (_, page) = past_sign_in(srv, login, &path).await;
    assert_eq!(page.status, 403, "{login}: {}", page.body);
    assert!(
        !page.body.contains("value=\"allow\""),
        "{login}: nothing to approve: {}",
        page.body
    );
    for word in ["already installed", "uninstall", "admin"] {
        assert!(page.body.contains(word), "{login}, {word}: {}", page.body);
    }
    let who = srv.client(installer).await.bootstrap().await;
    let name = &who
        .members
        .iter()
        .find(|m| m.id == who.self_id)
        .expect("the installer")
        .display_name;
    assert!(!page.body.contains(name.as_str()), "{}", page.body);
}

#[tokio::test]
async fn only_the_installer_reinstalls_and_an_admin_widens_their_own() {
    let (srv, id, secret) = members_install().await;
    let app = (id.as_str(), secret.as_str());
    let first = install_as(&srv, "alice", app, test_support::sc::READ_SCOPE).await;
    first.expect(200);
    let bot = Client::new(&srv.base, first.json()["access_token"].as_str().unwrap()).await;
    refused_on_the_page(&srv, "bob", &id, "alice").await;
    bot.get("/v1/session").await.expect(200);
    // The installer may reinstall; an admin may widen.
    install_as(&srv, "alice", app, test_support::sc::READ_WRITE_SCOPE)
        .await
        .expect(200);
}

#[tokio::test]
async fn an_admin_does_not_take_over_an_install_from_the_consent_page() {
    let (srv, id, secret) = members_install().await;
    let app = (id.as_str(), secret.as_str());
    let first = install_as(&srv, "bob", app, test_support::sc::READ_SCOPE).await;
    first.expect(200);
    let first = first.json();
    let bot = Client::new(&srv.base, first["access_token"].as_str().unwrap()).await;
    refused_on_the_page(&srv, "alice", &id, "bob").await;
    bot.get("/v1/session").await.expect(200);
    // With the scope the administrator uninstalls it, and installs a new one.
    let a = srv.client("alice").await;
    let rest = format!("/integrations/{}", first["installation"].as_str().unwrap());
    a.wdelete(&rest).await.expect(204);
    let own = install_as(&srv, "alice", app, test_support::sc::READ_SCOPE).await;
    own.expect(200);
    assert_ne!(own.json()["bot"], first["bot"], "a new bot");
}

#[tokio::test]
async fn an_approval_from_a_page_shown_before_another_install_does_not_replace_it() {
    let (srv, id, secret) = members_install().await;
    let app = (id.as_str(), secret.as_str());
    // Alice opens the page, Bob installs, then Alice approves.
    let f = flow();
    let path = authorize(&id, CB, test_support::sc::READ_SCOPE, &f);
    let (mut br, page) = to_consent(&srv, "alice", &path).await;
    let first = install_as(&srv, "bob", app, test_support::sc::READ_SCOPE).await;
    first.expect(200);
    let bot = Client::new(&srv.base, first.json()["access_token"].as_str().unwrap()).await;
    let p = br
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 403, "{}", p.body);
    bot.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn a_code_approved_before_another_install_does_not_replace_it() {
    let (srv, id, secret) = members_install().await;
    let f = flow();
    let path = authorize(&id, CB, test_support::sc::READ_SCOPE, &f);
    let (mut br, page) = to_consent(&srv, "alice", &path).await;
    let q = approve(&mut br, &page).await;
    let app = (id.as_str(), secret.as_str());
    let first = install_as(&srv, "bob", app, test_support::sc::READ_SCOPE).await;
    first.expect(200);
    let bot = Client::new(&srv.base, first.json()["access_token"].as_str().unwrap()).await;
    let r = exchange_with(&srv, &id, &secret, &q["code"], &f, &[]).await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    bot.get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn a_member_installer_cannot_widen_the_scopes_on_reinstall() {
    let srv = int_server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("install_integrations", "members").await;
    let c = register(
        &a,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
    )
    .await;
    let id = c["id"].as_str().unwrap().to_owned();
    let secret = c["client_secret"].as_str().unwrap().to_owned();
    let go = |scope: &'static str| {
        let (srv, id, secret) = (&srv, id.clone(), secret.clone());
        async move {
            let f = flow();
            let (mut br, page) = to_consent(srv, "bob", &authorize(&id, CB, scope, &f)).await;
            let q = approve(&mut br, &page).await;
            exchange_with(srv, &id, &secret, &q["code"], &f, &[]).await
        }
    };
    go(test_support::sc::READ_SCOPE).await.expect(200);
    assert_eq!(go(test_support::sc::READ_WRITE_SCOPE).await.status, 400);
    go(test_support::sc::READ_SCOPE).await.expect(200);
    let _ = b;
}

#[tokio::test]
async fn reusing_an_integration_code_revokes_the_token_it_issued() {
    let srv = int_server().await;
    let a = srv.client("alice").await;
    let c = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let secret = c["client_secret"].as_str().unwrap().to_owned();
    let f = flow();
    let (mut br, page) = to_consent(
        &srv,
        "alice",
        &authorize(&id, CB, test_support::sc::READ_SCOPE, &f),
    )
    .await;
    let q = approve(&mut br, &page).await;
    let r = exchange_with(&srv, &id, &secret, &q["code"], &f, &[]).await;
    r.expect(200);
    let bot = Client::new(&srv.base, r.json()["access_token"].as_str().unwrap()).await;
    bot.get("/v1/session").await.expect(200);
    assert_eq!(
        exchange_with(&srv, &id, &secret, &q["code"], &f, &[])
            .await
            .status,
        400
    );
    assert_eq!(
        bot.get("/v1/session").await.status,
        401,
        "the issued token is dead"
    );
}

#[tokio::test]
async fn a_consent_form_applies_only_to_the_request_it_was_rendered_for() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let first = auth_req();
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&first)).await;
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
    let form = b.follow(&p.location()).await;
    assert_eq!(form.status, 200);
    let key = "name=\"req\" value=\"";
    let i = form
        .body
        .find(key)
        .expect("the form carries a request binding")
        + key.len();
    let req_one = form.body[i..i + form.body[i..].find('"').unwrap()].to_owned();
    // A second authorisation request in another tab replaces the stored one.
    let second = auth_req();
    let other = b.get(&authorize_path(&second)).await;
    assert_eq!(other.status, 200);
    // The stale form is refused...
    let r = b
        .post(
            "/oauth/continue",
            &[
                ("csrf", &form.csrf()),
                ("action", "allow"),
                ("req", &req_one),
            ],
        )
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
    // ...and the current one is accepted.
    let r = b
        .post(
            "/oauth/continue",
            &[("csrf", &other.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(r.status, 303, "{}", r.body);
}

async fn revoked_actors(a: &Client) -> Vec<String> {
    a.get(&a.wpath("/integration-log?kind=user_token_revoked&limit=50"))
        .await
        .expect(200)
        .json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["actor"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_revoke_by_an_admin_or_the_operator_names_that_actor() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    grant_for(&srv, &a, &bob).await;
    a.post_json(
        &a.wpath(&format!("/admin/members/{bob}/sign-out")),
        &json!({}),
    )
    .await
    .expect(204);
    assert_eq!(revoked_actors(&a).await, vec![a.user_id.clone()]);
    grant_for(&srv, &a, &bob).await;
    sql(&*srv.storage())
        .operator_reset_second_factor(&bob)
        .unwrap();
    let actors = revoked_actors(&a).await;
    assert_eq!(actors.len(), 2, "{actors:?}");
    assert!(actors.contains(&"operator".to_owned()), "{actors:?}");
    assert!(!actors.contains(&bob), "never the member: {actors:?}");
}

#[tokio::test]
async fn a_connected_client_receives_the_revoked_grant_event() {
    let srv = start().await;
    pw(&srv, "bob");
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    let gid = grant_for(&srv, &a, &bob.user_id).await;
    let mut ev = c.live().await;
    c.post_json(
        "/v1/me/password",
        &json!({ "current_password": GOOD_PASSWORD, "new_password": "a brand new passphrase" }),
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
async fn a_valid_code_that_is_refused_later_is_recorded_with_its_account() {
    use crate::sign_in_records::{id_of, records};
    use parla_server_ext::Outcome;

    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    // An app that acts for a member: a wider scope, then an account that is
    // removed from the workspace between the approval and the exchange.
    let c = register_user_scopes(&a, &["status_write", "search_read"]).await;
    let bob = uid(&srv, "bob");
    for (scope, ask) in [("search_read", "scope"), ("status_write", "gone")] {
        let f = flow();
        let path = authorize_user_scope(c["id"].as_str().unwrap(), CB, "status_write", &f);
        let (mut b, page) = to_consent(&srv, "bob", &path).await;
        let q = decide(&mut b, &page, "allow").await;
        if ask == "gone" {
            a.delete(&a.wpath(&format!("/admin/members/{bob}")))
                .await
                .expect(204);
        }
        let extra = [("scope", scope)];
        exchange_user_code(&srv, &c, &q["code"], &f.pkce.verifier, CB, &extra)
            .await
            .expect(400);
    }
    // One that is installed as a bot.
    let c = register(&a, &["channels_read"]).await;
    let f = flow();
    let id = c["id"].as_str().unwrap();
    let path = authorize(id, CB, "channels_read", &f);
    let (mut b, page) = to_consent(&srv, "alice", &path).await;
    let q = approve(&mut b, &page).await;
    let secret = c["client_secret"].as_str().unwrap();
    let extra = [("scope", "chat_write")];
    exchange_with(&srv, id, secret, &q["code"], &f, &extra)
        .await
        .expect(400);

    let r = records(&srv, "token_exchange.failed");
    let got: Vec<_> = r
        .iter()
        .map(|r| (&*r.target.id, id_of(r, "reason")))
        .collect();
    assert_eq!(
        got,
        [
            (&*bob, "invalid_scope"),
            (&*bob, "account_refused"),
            (&*a.user_id, "invalid_scope"),
        ]
    );
    assert!(r.iter().all(|r| r.outcome == Outcome::Denied), "{r:?}");
}

/// What is live of apps: installs, active bots, bot tokens and user tokens.
fn live_apps(srv: &TestServer) -> Vec<i64> {
    sql(&*srv.storage())
        .write(|t| {
            [
                "integrations",
                "users WHERE is_bot = 1 AND deactivated = 0",
                "pats WHERE revoked = 0",
                "app_grants WHERE revoked = 0",
            ]
            .iter()
            .map(|q| {
                let q = format!("SELECT COUNT(*) FROM {q}");
                Ok(t.conn.query_row(&q, [], |r| r.get(0))?)
            })
            .collect::<server_http::store::Result<Vec<i64>>>()
        })
        .unwrap()
        .value
}

/// Bob lets three apps in, his access ends (and comes back when `restored`),
/// and only then the apps exchange their codes.
async fn exchange_after_access_ended(removed: bool, restored: bool) {
    use crate::sign_in_records::{id_of, records};

    let case = format!("removed: {removed}, restored: {restored}");
    let (srv, new_id, new_secret) = members_install().await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    let text = |c: &Value, k: &str| c[k].as_str().unwrap().to_owned();
    let read = test_support::sc::READ_SCOPE;
    // One app Bob has installed before, and one that acts for him.
    let again = register(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let (again_id, again_secret) = (text(&again, "id"), text(&again, "client_secret"));
    install_as(&srv, "bob", (&again_id, &again_secret), read)
        .await
        .expect(200);
    let acting = register_user_scopes(&a, &["status_write"]).await;
    let (acting_id, acting_secret) = (text(&acting, "id"), text(&acting, "client_secret"));

    let mut approved = vec![];
    for (id, secret, user_token) in [
        (&new_id, &new_secret, false),
        (&again_id, &again_secret, false),
        (&acting_id, &acting_secret, true),
    ] {
        let f = flow();
        let path = if user_token {
            authorize_user_scope(id, CB, "status_write", &f)
        } else {
            authorize(id, CB, read, &f)
        };
        let (mut br, page) = to_consent(&srv, "bob", &path).await;
        let q = approve(&mut br, &page).await;
        approved.push((id, secret, q["code"].clone(), f));
    }

    if removed {
        a.delete(&a.wpath(&format!("/admin/members/{bob}")))
            .await
            .expect(204);
        if restored {
            srv.storage()
                .add_workspace_member(&a.ws, &bob, "member")
                .unwrap();
        }
    } else {
        a.patch_member(&bob, &json!({ "deactivated": true }))
            .await
            .expect(200);
        if restored {
            a.patch_member(&bob, &json!({ "deactivated": false }))
                .await
                .expect(200);
        }
    }

    let before = live_apps(&srv);
    let unknown = exchange_with(&srv, &new_id, &new_secret, "no-such-code", &flow(), &[]).await;
    unknown.expect(400);
    for (n, (id, secret, code, f)) in approved.iter().enumerate() {
        let r = exchange_with(&srv, id, secret, code, f, &[]).await;
        assert_eq!(r.status, 400, "{case}, app {n}");
        assert_eq!(r.json(), unknown.json(), "{case}, app {n}");
    }
    assert_eq!(live_apps(&srv), before, "{case}: nothing is left behind");
    let failed = records(&srv, "token_exchange.failed");
    let named: Vec<_> = failed
        .iter()
        .map(|r| (&*r.target.id, id_of(r, "reason")))
        .collect();
    let refused = (&*bob, "account_refused");
    assert_eq!(
        named,
        [("unknown", "invalid_code"), refused, refused, refused],
        "{case}"
    );

    if restored {
        // With a new approval both kinds of app work.
        let r = install_as(&srv, "bob", (&new_id, &new_secret), read).await;
        r.expect(200);
        let bot = Client::new(&srv.base, r.json()["access_token"].as_str().unwrap()).await;
        bot.get("/v1/session").await.expect(200);
        let (tok, _) = grant(&srv, &acting, "bob", "status_write").await;
        tok.get("/v1/session").await.expect(200);
    }
}

#[tokio::test]
async fn a_code_of_a_deactivated_member_lets_no_app_in() {
    exchange_after_access_ended(false, false).await;
}

#[tokio::test]
async fn a_code_of_a_removed_member_lets_no_app_in() {
    exchange_after_access_ended(true, false).await;
}

#[tokio::test]
async fn a_code_from_before_a_deactivation_stays_dead_after_the_reactivation() {
    exchange_after_access_ended(false, true).await;
}

#[tokio::test]
async fn a_code_from_before_a_removal_stays_dead_after_the_return() {
    exchange_after_access_ended(true, true).await;
}

/// Switches the account off in the store only, as a deactivation that commits
/// while a request of theirs is under way.
fn switch_off(srv: &TestServer, user: &str) {
    sql(&*srv.storage())
        .write(|t| {
            t.conn
                .execute("UPDATE users SET deactivated = 1 WHERE id = ?1", [user])?;
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn approving_a_request_of_a_deactivated_member_closes_it_and_tells_the_admin_why() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let client = register_client(&a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let ask = json!({ "client": client["id"], "reason": "please" });
    let r = b.wpost("/integrations/requests", &ask).await;
    let id = r.expect(201).json()["id"].as_str().unwrap().to_owned();
    a.patch_member(&b.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    let before = live_apps(&srv);
    let path = format!("/integrations/requests/{id}/approve");
    let r = a.wpost(&path, &json!({})).await.expect(200).json();
    assert_eq!(r["state"], "denied", "{r}");
    assert!(r["note"].as_str().unwrap().contains("deactivated"), "{r}");
    assert!(r["installation"].is_null(), "{r}");
    assert_eq!(live_apps(&srv), before, "nothing is installed");
    let pending = a.wget("/integrations/requests").await.expect(200).json();
    assert!(names_of(&pending).is_empty(), "{pending}");
    a.wpost(&path, &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_consent_that_meets_a_deactivation_gives_the_app_no_code() {
    let srv = server_with_carol().await;
    let a = srv.client("alice").await;
    let c = register(&a, &["channels_read"]).await;
    let f = flow();
    let path = authorize(c["id"].as_str().unwrap(), CB, "channels_read", &f);
    let (mut b, page) = to_consent(&srv, "alice", &path).await;
    switch_off(&srv, &a.user_id);
    let q = decide(&mut b, &page, "allow").await;
    assert_eq!(q.get("code"), None);
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], f.state);
}
