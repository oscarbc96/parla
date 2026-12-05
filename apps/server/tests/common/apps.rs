//! Apps, bots and webhooks: the OAuth callback, channels made for them, the
//! deliveries an app receiver got, and an image host.

use super::auth::{Pkce, pkce};
use super::auto::*;
use super::files_search::png;
use super::http::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The conversation `name` created by `c`.
pub async fn channel(c: &Client, name: &str, kind: &str, members: &[&str]) -> String {
    c.create_channel(name, kind, members).await.id
}

pub async fn add_member(c: &Client, conv: &str, user: &str) {
    c.post_json(
        &c.wpath(&format!("/conversations/{conv}/members")),
        &json!({ "user_ids": [user] }),
    )
    .await
    .expect(200);
}

/// The path of a new webhook of `conv`, as `a` created it.
pub async fn hook_path(a: &Client, conv: &str) -> String {
    let hook = a
        .wpost("/webhooks", &json!({ "conversation": conv, "name": "CI" }))
        .await
        .json();
    hook["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&a.base)
        .unwrap()
        .to_owned()
}

pub async fn raw_message(c: &Client, conv: &str, ts: u64) -> Value {
    let r = c
        .wget(&format!("/conversations/{conv}/messages/{ts}"))
        .await;
    r.expect(200);
    r.json()
}

pub const CB: &str = "https://app.example.org/callback";

/// What the receiver was sent so far as `(type, data)`.
pub fn got(rx: &Receiver) -> Vec<(String, Value)> {
    rx.deliveries()
        .iter()
        .map(|h| {
            let j = h.json();
            (
                j["type"].as_str().unwrap_or_default().to_owned(),
                j["data"].clone(),
            )
        })
        .collect()
}

pub fn count(rx: &Receiver, ty: &str) -> usize {
    got(rx).iter().filter(|(t, _)| t == ty).count()
}

/// A tiny image host that counts its requests: `*.png` is a PNG, anything
/// else plain text.
pub async fn start_images() -> (u16, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                break;
            };
            let hits = h2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                hits.fetch_add(1, Ordering::SeqCst);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let (ty, body) = if path.ends_with(".png") {
                    ("image/png", png(16, 16))
                } else {
                    ("text/plain", b"nope".to_vec())
                };
                let h = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(h.as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, hits)
}

pub fn relay_key() -> String {
    "relay-key-".to_owned() + &"k".repeat(20)
}

/// The PKCE pair and the state of one OAuth authorization.
pub struct Flow {
    pub pkce: Pkce,
    pub state: String,
}

pub fn flow() -> Flow {
    Flow {
        pkce: pkce(),
        state: parla_server::auth::tokens::random_token(12),
    }
}

/// The named scopes as the server stores them (fixed order).
pub fn ex(old: &[&str]) -> Value {
    let v: Vec<String> = old.iter().map(|s| (*s).to_owned()).collect();
    json!(parla_protocol::scopes::expand(&v).unwrap())
}

pub fn device(token: &str) -> Value {
    json!({"platform": "ios", "token": token, "app_id": "org.example.app", "locale": "en", "device_class": "mobile"})
}
