//! Throwaway: writes every server page to $PARLA_SHOTS for screenshots.

use test_support as common;

use common::accounts::invite_url;
use common::apps::{CB, flow};
use common::auth::*;
use common::http::Client;
use serde_json::json;

fn save(name: &str, body: &[u8]) {
    let dir = std::env::var("PARLA_SHOTS").unwrap();
    std::fs::write(format!("{dir}/{name}.html"), body).unwrap();
}

#[tokio::test]
async fn pages() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    save("signin", p.body.as_bytes());
    let csrf = p.csrf();
    let bad = b
        .post("/signin", &[("csrf", &csrf), ("identifier", "alice"), ("password", "nope-nope-nope")])
        .await;
    save("signin-error", bad.body.as_bytes());
    let c = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "description": "d", "redirect_uris": [CB],
                     "scopes": ["history_read", "chat_write", "channels_manage", "users_email_read", "subscriptions"],
                     "user_scopes": ["status_write", "search_read", "post_as_user"] }),
        )
        .await
        .json();
    let f = flow();
    let mut b = Browser::new(&srv);
    for (name, key, scope) in [
        ("consent", "scope", "history_read chat_write channels_manage users_email_read subscriptions"),
        ("user-consent", "user_scope", "status_write search_read post_as_user"),
    ] {
        let q = serde_urlencoded::to_string([
            ("response_type", "code"),
            ("client_id", c["id"].as_str().unwrap()),
            ("redirect_uri", CB),
            ("state", f.state.as_str()),
            ("code_challenge", f.pkce.challenge.as_str()),
            ("code_challenge_method", "S256"),
            (key, scope),
        ])
        .unwrap();
        let mut p = b.get(&format!("/oauth/authorize?{q}")).await;
        if p.body.contains("name=\"identifier\"") {
            p = b
                .post("/signin", &[("csrf", &p.csrf()), ("identifier", "alice"), ("password", GOOD_PASSWORD)])
                .await;
        }
        if p.status == 303 {
            p = b.follow(&p.location()).await;
        }
        save(name, p.body.as_bytes());
    }
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = if p.status == 303 { b.follow(&p.location()).await } else { p };
    save("continue", p.body.as_bytes());
    let url = invite_url(&a, json!({ "role": "member" })).await;
    let path = url.strip_prefix(&srv.base).unwrap();
    let mut b = Browser::new(&srv);
    let p = b.get(path).await;
    save("invite", p.body.as_bytes());
    let p = b
        .post(path, &[("csrf", &p.csrf()), ("handle", "newperson"), ("email", "new@example.org"), ("password", "short")])
        .await;
    save("invite-error", p.body.as_bytes());
    for (name, path) in [
        ("invalid-request", "/oauth/authorize"),
        ("reset", "/reset"),
        ("reset-gone", "/reset/nothing"),
        ("invite-gone", "/invite/nothing"),
    ] {
        save(name, Browser::new(&srv).get(path).await.body.as_bytes());
    }
    let l = a.post_json("/v1/me/passkeys/link", &json!({})).await.json();
    let mut b = Browser::new(&srv);
    b.get(l["url"].as_str().unwrap().strip_prefix(&srv.base).unwrap()).await;
    save("passkeys-empty", b.get("/security/passkeys").await.body.as_bytes());
    let c = Client::raw(&srv.base, "");
    save("unsubscribe", &c.get("/v1/unsubscribe/abc").await.body);
    save("guest-bad", &c.get("/call/short").await.body);
    let empty = start_empty(|_| {}).await;
    save("setup", Browser::new(&empty).get("/setup").await.body.as_bytes());
}
