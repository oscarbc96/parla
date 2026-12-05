//! Helpers of the calls, drafts, sidebar and sharing tests: paths relative to the
//! workspace, media-server options and a token decoder.
#![allow(dead_code, clippy::missing_panics_doc)]

use hmac::{Hmac, KeyInit, Mac};
use parla_protocol::DurableEvent;
use serde_json::{Value, json};
use sha2::Sha256;

use super::http::{Client, Opts, Resp, TestServer, event_type};

pub const MEDIA_KEY: &str = "0123456789abcdef0123456789abcdef";
pub const MEDIA_URL: &str = "wss://media.example.org";

/// Server options with a media server configured.
pub fn with_media() -> Opts {
    Opts {
        tweak: Box::new(|cfg| {
            cfg.media = Some(parla_server::features::MediaConfig {
                url: MEDIA_URL.into(),
                key: MEDIA_KEY.into(),
                token_ttl_s: 300,
            });
        }),
        ..Opts::default()
    }
}

impl Client {
    pub async fn wget(&self, rest: &str) -> Resp {
        self.get(&self.wpath(rest)).await
    }
    pub async fn wput(&self, rest: &str, body: &Value) -> Resp {
        self.put_json(&self.wpath(rest), body).await
    }
    pub async fn wpost(&self, rest: &str, body: &Value) -> Resp {
        self.post_json(&self.wpath(rest), body).await
    }
    pub async fn wpatch(&self, rest: &str, body: &Value) -> Resp {
        self.patch_json(&self.wpath(rest), body).await
    }
    pub async fn wdelete(&self, rest: &str) -> Resp {
        self.delete(&self.wpath(rest)).await
    }
    /// `POST /conversations/{c}/calls`.
    pub async fn call_start(&self, conv: &str, body: &Value) -> Resp {
        self.wpost(&format!("/conversations/{conv}/calls"), body)
            .await
    }
    pub async fn call_action(&self, call: &str, action: &str) -> Resp {
        self.wpost(&format!("/calls/{call}/{action}"), &json!({}))
            .await
    }
    pub async fn dm_with(&self, other: &Client) -> String {
        let r = self.direct(&[other.user_id.as_str()]).await;
        r.expect(200);
        r.json()["id"].as_str().unwrap().to_owned()
    }
}

pub fn ev_json(e: &DurableEvent) -> Value {
    serde_json::to_value(e).unwrap()
}

/// The events of type `ty`, as JSON.
pub fn of_json(evs: &[DurableEvent], ty: &str) -> Vec<Value> {
    evs.iter()
        .filter(|e| event_type(&e.event) == ty)
        .map(ev_json)
        .collect()
}

pub fn event_names(evs: &[DurableEvent]) -> Vec<String> {
    evs.iter().map(|e| event_type(&e.event)).collect()
}

fn b64url_decode(s: &str) -> Vec<u8> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => panic!("not base64url: {s}"),
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Header, claims and whether the HS256 signature verifies under `key`.
pub fn decode_token(token: &str, key: &str) -> (Value, Value, bool) {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3, "a compact token");
    let header: Value = serde_json::from_slice(&b64url_decode(parts[0])).unwrap();
    let claims: Value = serde_json::from_slice(&b64url_decode(parts[1])).unwrap();
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(format!("{}.{}", parts[0], parts[1]).as_bytes());
    let ok = mac.verify_slice(&b64url_decode(parts[2])).is_ok();
    (header, claims, ok)
}

impl TestServer {
    pub fn mailer(&self) -> std::sync::Arc<parla_server::auth::CapturingMailer> {
        let m = std::sync::Arc::new(parla_server::auth::CapturingMailer::default());
        self.state.auth.set_mailer(m.clone());
        m
    }
}
