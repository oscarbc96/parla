//! Accounts and workspaces made for a test: passwords, extra workspaces,
//! invites and app grants.

use super::auth::*;
use super::http::*;
use parla_server::store::sql;
use serde_json::{Value, json};

pub const PW: &str = "correct horse battery";

pub async fn new_ws(a: &Client, name: &str) -> Client {
    let r = a
        .post_json("/v1/admin/workspaces", &json!({ "name": name }))
        .await;
    r.expect(201);
    a.on(r.json()["id"].as_str().unwrap())
}

pub async fn invite_url(c: &Client, body: Value) -> String {
    let r = c.post_json(&c.wpath("/admin/invites"), &body).await;
    r.expect(201);
    r.json()["url"].as_str().unwrap().to_owned()
}

pub async fn invite_token(c: &Client, body: Value) -> String {
    invite_url(c, body)
        .await
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned()
}

pub fn pw(srv: &TestServer, login: &str) {
    give_password(srv, login, GOOD_PASSWORD);
}

/// An app of the workspace and a live grant of `user` for it; returns the
/// grant id.
pub async fn grant_for(srv: &TestServer, a: &Client, user: &str) -> String {
    let c = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Planner", "redirect_uris": ["https://app.example.org/callback"],
                     "scopes": [], "user_scopes": ["status_write"] }),
        )
        .await;
    c.expect(201);
    let client = c.json()["id"].as_str().unwrap().to_owned();
    sql(&*srv.storage())
        .create_app_grant(&client, user, &["status_write".to_owned()], "no-code")
        .unwrap()
        .value
        .id
}

pub const GUEST_PW: &str = "guest passphrase here";

/// Labs, a second workspace where alice administers and carol is a member.
pub async fn labs_with_member(srv: &TestServer, a: &Client, c: &Client) -> Client {
    let labs_with_member = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let id = labs_with_member["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&id, &c.user_id, "member")
        .unwrap();
    a.on(&id)
}
