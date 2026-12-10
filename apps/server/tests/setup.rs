//! First-owner setup on an empty database.

use test_support as common;

use std::sync::{Arc, Mutex};

use common::auth::*;
use common::http::{Client, TestServer};
use protocol::ErrorCode;

const TOKEN: &str = "setup-token-for-tests";
const OWNER_PW: &str = "owner passphrase here";

fn form<'a>(csrf: &'a str, token: &'a str, pw: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![
        ("csrf", csrf),
        ("setup_token", token),
        ("workspace", "Acme"),
        ("handle", "ada"),
        ("display_name", "Ada"),
        ("email", "ada@example.org"),
        ("password", pw),
    ]
}

async fn empty() -> TestServer {
    start_empty(|_| {}).await
}

#[tokio::test]
async fn an_empty_server_starts_and_serves_discovery_but_has_no_users() {
    let srv = empty().await;
    let d: serde_json::Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d["organisation"]["name"], "Parla");
    assert_eq!(
        parla_server::store::sql(&*srv.storage())
            .user_count()
            .unwrap(),
        0
    );
    Client::raw(&srv.base, "anything")
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[tokio::test]
async fn setup_creates_the_workspace_and_its_owner_once() {
    let srv = empty().await;
    let mut b = Browser::new(&srv);
    let p = b.get("/setup").await;
    assert_eq!(p.status, 200);
    let csrf = p.csrf();
    // Wrong token: nothing is created.
    let p = b
        .post("/setup", &form(&csrf, "wrong-token", OWNER_PW))
        .await;
    assert_eq!(p.status, 403);
    assert_eq!(
        parla_server::store::sql(&*srv.storage())
            .user_count()
            .unwrap(),
        0
    );
    // Weak password: nothing is created and the token still works.
    let p = b.post("/setup", &form(&csrf, TOKEN, "short")).await;
    assert_eq!(p.status, 400);
    assert_eq!(
        parla_server::store::sql(&*srv.storage())
            .user_count()
            .unwrap(),
        0
    );
    // The real thing.
    let p = b.post("/setup", &form(&csrf, TOKEN, OWNER_PW)).await;
    assert_eq!(p.status, 200, "{}", p.body);
    // The owner signs in through the normal flow and owns the workspace.
    let s = sign_in(&srv, "ada", OWNER_PW).await;
    assert_eq!(s.scope, "chat admin");
    let c = s.client(&srv).await;
    let session = c.get("/v1/session").await.expect(200).json();
    assert_eq!(session["workspaces"][0]["name"], "Acme");
    assert_eq!(session["workspaces"][0]["role"], "owner");
    let boot = c.bootstrap().await;
    assert!(
        boot.conversations
            .iter()
            .any(|c| c.name.as_deref() == Some("general"))
    );
    // Email works as a login too.
    sign_in(&srv, "ada@example.org", OWNER_PW).await;
}

#[tokio::test]
async fn setup_is_refused_the_second_time() {
    let srv = empty().await;
    let mut b = Browser::new(&srv);
    let csrf = b.get("/setup").await.csrf();
    assert_eq!(
        b.post("/setup", &form(&csrf, TOKEN, OWNER_PW)).await.status,
        200
    );
    // The page is gone ...
    assert_eq!(Browser::new(&srv).get("/setup").await.status, 404);
    // ... and a post with a valid session and token is refused.
    let p = b.post("/setup", &form(&csrf, TOKEN, OWNER_PW)).await;
    assert_eq!(p.status, 409);
    assert_eq!(
        parla_server::store::sql(&*srv.storage())
            .user_count()
            .unwrap(),
        1
    );
    // A second browser that loaded the page earlier fares no better.
    let mut other = Browser::new(&srv);
    other.cookie = b.cookie.clone();
    assert_eq!(
        other
            .post("/setup", &form(&csrf, TOKEN, OWNER_PW))
            .await
            .status,
        409
    );
}

#[tokio::test]
async fn setup_needs_csrf() {
    let srv = empty().await;
    let mut b = Browser::new(&srv);
    b.get("/setup").await;
    let p = b.post("/setup", &form("", TOKEN, OWNER_PW)).await;
    assert_eq!(p.status, 403);
    let mut nobody = Browser::new(&srv);
    assert_eq!(
        nobody
            .post("/setup", &form("x", TOKEN, OWNER_PW))
            .await
            .status,
        403
    );
    assert_eq!(
        parla_server::store::sql(&*srv.storage())
            .user_count()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn wrong_setup_tokens_are_throttled() {
    let srv = start_empty(|c| c.auth.throttle.free_address = 2).await;
    let mut b = Browser::new(&srv);
    let csrf = b.get("/setup").await.csrf();
    for k in 0..3 {
        let p = b
            .post("/setup", &form(&csrf, &format!("guess-{k}"), OWNER_PW))
            .await;
        assert_eq!(p.status, 403);
    }
    // Even the right token waits.
    let p = b.post("/setup", &form(&csrf, TOKEN, OWNER_PW)).await;
    assert_eq!(p.status, 429);
}

#[tokio::test]
async fn a_random_setup_token_is_printed_on_start() {
    let srv = start_with(|c| {
        c.dev_tokens.clear();
        c.seed_demo = false;
    })
    .await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    srv.state
        .auth
        .set_console(move |s| l.lock().unwrap().push(s.to_owned()));
    srv.state.auth.announce_setup();
    let printed = lines.lock().unwrap().join("\n");
    let token = printed.rsplit(": ").next().unwrap().trim().to_owned();
    assert!(token.len() >= 32, "{printed}");
    let mut b = Browser::new(&srv);
    let csrf = b.get("/setup").await.csrf();
    assert_eq!(
        b.post("/setup", &form(&csrf, &token, OWNER_PW))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_server_with_users_has_no_setup() {
    let srv = start().await;
    assert_eq!(Browser::new(&srv).get("/setup").await.status, 404);
}
