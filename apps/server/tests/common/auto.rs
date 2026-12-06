//! Helpers of the automation and document tests: bots,
//! a recording HTTP receiver, signature checks and frame helpers.
#![allow(dead_code, clippy::missing_panics_doc)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use parla_protocol::ServerFrame;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::http::{Client, Events, Got, TestServer};

/// Creates a bot as `admin` and returns its id.
pub async fn make_bot(admin: &Client, handle: &str) -> String {
    let r = admin
        .wpost(
            "/bots",
            &json!({ "handle": handle, "display_name": handle, "description": "a test bot" }),
        )
        .await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

/// A client holding a new token of the bot.
pub async fn bot_client(srv: &TestServer, admin: &Client, bot: &str, scopes: &[&str]) -> Client {
    let r = admin
        .wpost(
            &format!("/bots/{bot}/tokens"),
            &json!({ "name": "t", "scopes": scopes }),
        )
        .await;
    r.expect(201);
    let token = r.json()["token"].as_str().unwrap().to_owned();
    Client::new(&srv.base, &token).await
}

/// A bot with a token of `read write commands subscriptions`, added to `conv`.
pub async fn full_bot(
    srv: &TestServer,
    admin: &Client,
    handle: &str,
    conv: Option<&str>,
) -> (String, Client) {
    let id = make_bot(admin, handle).await;
    let c = bot_client(
        srv,
        admin,
        &id,
        &super::sc::of(&[
            super::sc::READS,
            super::sc::WRITES,
            &["commands"],
            &["subscriptions"],
        ]),
    )
    .await;
    if let Some(conv) = conv {
        admin
            .post_json(
                &admin.wpath(&format!("/conversations/{conv}/members")),
                &json!({ "user_ids": [id] }),
            )
            .await
            .expect(200);
    }
    (id, c)
}

impl Client {}

/// Every frame as JSON until the socket is quiet for `quiet`, with the control frames left out.
pub async fn jsons(e: &mut Events, quiet: Duration) -> Vec<Value> {
    let mut out = vec![];
    while let Got::Frame(f) = e.next(quiet).await {
        match f {
            ServerFrame::Hello { .. } | ServerFrame::Pong | ServerFrame::Reset { .. } => {}
            other => out.push(serde_json::to_value(&other).unwrap()),
        }
    }
    out
}

pub async fn quiet_jsons(e: &mut Events) -> Vec<Value> {
    jsons(e, Duration::from_millis(400)).await
}

pub fn of_kind<'a>(frames: &'a [Value], ty: &str) -> Vec<&'a Value> {
    frames.iter().filter(|f| f["type"] == ty).collect()
}

// ---------------------------------------------------------------- the receiver

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Hit {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub location: Option<String>,
}

impl Answer {
    pub fn ok() -> Self {
        Self::status(200)
    }
    pub fn status(status: u16) -> Self {
        Self {
            status,
            body: b"{}".to_vec(),
            location: None,
        }
    }
    pub fn json(v: &Value) -> Self {
        Self {
            status: 200,
            body: serde_json::to_vec(v).unwrap(),
            location: None,
        }
    }
}

pub struct Receiver {
    pub port: u16,
    pub hits: Arc<Mutex<Vec<Hit>>>,
    /// While false, verification requests are answered with a wrong challenge.
    pub verify_ok: Arc<std::sync::atomic::AtomicBool>,
}

impl Receiver {
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
    pub fn hits(&self) -> Vec<Hit> {
        self.hits.lock().unwrap().clone()
    }
    /// The hits that are not URL verifications.
    pub fn deliveries(&self) -> Vec<Hit> {
        self.hits()
            .into_iter()
            .filter(|h| h.json()["type"] != "url_verification")
            .collect()
    }
    /// Waits until `n` deliveries arrived (or panics after five seconds).
    pub async fn wait_deliveries(&self, n: usize) -> Vec<Hit> {
        for _ in 0..100 {
            let d = self.deliveries();
            if d.len() >= n {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("expected {n} deliveries, got {}", self.deliveries().len());
    }
}

/// A receiver that answers verification requests correctly and everything
/// else with `handler(&hit)`.
pub async fn start_receiver(handler: impl Fn(&Hit) -> Answer + Send + Sync + 'static) -> Receiver {
    start_receiver_slow(Duration::ZERO, handler).await
}

/// [`start_receiver`] that waits `delay` (without blocking the runtime)
/// before it answers anything but a verification.
pub async fn start_receiver_slow(
    delay: Duration,
    handler: impl Fn(&Hit) -> Answer + Send + Sync + 'static,
) -> Receiver {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits: Arc<Mutex<Vec<Hit>>> = Arc::default();
    let handler = Arc::new(handler);
    let h2 = hits.clone();
    let verify_ok = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let v2 = verify_ok.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            let (handler, hits, v2) = (handler.clone(), h2.clone(), v2.clone());
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut tmp = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    match s.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.split("\r\n");
                let first = lines.next().unwrap_or_default();
                let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                let headers: Vec<(String, String)> = lines
                    .take_while(|l| !l.is_empty())
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                    .collect();
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                let mut body = buf[head_end..].to_vec();
                while body.len() < len {
                    match s.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&tmp[..n]),
                    }
                }
                let hit = Hit {
                    path,
                    headers,
                    body,
                };
                hits.lock().unwrap().push(hit.clone());
                let ans = match hit.json()["type"].as_str() {
                    Some("url_verification") => {
                        let ok = v2.load(std::sync::atomic::Ordering::SeqCst);
                        Answer::json(&json!({
                            "challenge": if ok { hit.json()["challenge"].clone() } else { json!("wrong") }
                        }))
                    }
                    _ => {
                        tokio::time::sleep(delay).await;
                        handler(&hit)
                    }
                };
                let mut out = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: application/json\r\n",
                    ans.status
                );
                if let Some(l) = &ans.location {
                    out.push_str(&format!("Location: {l}\r\n"));
                }
                out.push_str(&format!(
                    "Content-Length: {}\r\nConnection: close\r\n\r\n",
                    ans.body.len()
                ));
                let _ = s.write_all(out.as_bytes()).await;
                let _ = s.write_all(&ans.body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Receiver {
        port,
        hits,
        verify_ok,
    }
}

/// Server config that lets the preview and subscription fetcher reach `rx`.
pub fn allow_receiver(rx: &Receiver) -> impl FnOnce(&mut parla_server::Config) + Send + 'static {
    let port = rx.port;
    move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port];
        c.deliveries.allow_hosts = vec!["127.0.0.1".into()];
        c.deliveries.allow_ports = vec![port];
        c.deliveries.allow_http = true;
    }
}

/// What a receiver does with a delivery: the signature as the protocol says.
pub fn verify(secret: &str, hit: &Hit, now_s: u64) -> bool {
    let (Some(ts), Some(sig)) = (
        hit.header("x-parla-timestamp"),
        hit.header("x-parla-signature"),
    ) else {
        return false;
    };
    parla_server::automation::verify_signature(secret, ts, &hit.body, sig, now_s)
}
