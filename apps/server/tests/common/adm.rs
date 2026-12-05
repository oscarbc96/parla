//! Helpers of the credential and administration tests.
#![allow(dead_code, clippy::missing_panics_doc)]

use parla_protocol::DurableEvent;
use serde_json::{Value, json};

use super::http::{Client, Resp, TestServer};

impl Client {
    /// The same credential on another workspace.
    pub fn on(&self, ws: &str) -> Client {
        Client {
            ws: ws.to_owned(),
            ..self.clone()
        }
    }

    pub async fn settings(&self) -> Value {
        self.get(&self.wpath("/settings")).await.expect(200).json()
    }

    pub async fn patch_settings(&self, body: &Value) -> Resp {
        self.patch_json(&self.wpath("/settings"), body).await
    }

    pub async fn patch_member(&self, user: &str, body: &Value) -> Resp {
        self.patch_json(&self.wpath(&format!("/admin/members/{user}")), body)
            .await
    }

    pub async fn make_pat(&self, scopes: &[&str]) -> Resp {
        self.post_json(
            "/v1/me/tokens",
            &json!({ "name": "test token", "scopes": scopes }),
        )
        .await
    }

    pub async fn set_perm(&self, key: &str, level: &str) {
        self.patch_settings(&json!({ "permissions": { key: level } }))
            .await
            .expect(200);
    }
}

/// A client holding a fresh personal access token of `owner` with `scopes`.
pub async fn pat_client(srv: &TestServer, owner: &Client, scopes: &[&str]) -> (Client, Value) {
    let r = owner.make_pat(scopes).await;
    r.expect(201);
    let body = r.json();
    let token = body["token"].as_str().expect("token").to_owned();
    (Client::new(&srv.base, &token).await, body)
}

/// The id of a seeded user.
pub fn uid(srv: &TestServer, handle: &str) -> String {
    super::auth::user_id(srv, handle)
}

/// The `type`s of events, in order.
pub fn kinds(evs: &[DurableEvent]) -> Vec<String> {
    super::convs_people::types(evs)
}

impl Client {
    /// Opens the event socket of workspace `ws` (not the session's first).
    pub async fn try_events_on(
        &self,
        ws: &str,
    ) -> Result<super::http::Events, tokio_tungstenite::tungstenite::Error> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let url = format!(
            "{}/v1/workspaces/{ws}/events",
            self.base.replacen("http", "ws", 1)
        );
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", self.token).parse().unwrap(),
        );
        let (s, _) = tokio_tungstenite::connect_async(req).await?;
        Ok(super::http::Events { s })
    }

    /// Posts text to a conversation of workspace `ws`.
    pub async fn post_resp_on(&self, ws: &str, conv: &str, text: &str) -> Resp {
        self.post_json(
            &format!("/v1/workspaces/{ws}/conversations/{conv}/messages"),
            &json!({ "text": text }),
        )
        .await
    }
}
