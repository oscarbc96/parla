//! Shared state of a run: HTTP and WebSocket helpers over `serde_json::Value`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::{Fail, Settings};

pub use serde_json::Value as Json;

pub const WAIT: Duration = Duration::from_secs(5);
pub const QUIET: Duration = Duration::from_millis(300);

/// One test user.
#[derive(Clone, Debug)]
pub struct User {
    pub token: String,
    pub id: String,
    pub device_id: String,
    pub handle: String,
    pub role: String,
}

/// A raw HTTP answer.
pub struct R {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
}

impl R {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    }
    /// The error `code` of a protocol error body.
    pub fn code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    }
    /// Succeeds with the JSON body when the status is `want`.
    pub fn ok(&self, want: u16) -> Result<Value, Fail> {
        if self.status == want {
            Ok(self.json())
        } else {
            Err(Fail::Fail(format!(
                "expected {want}, got {}: {}",
                self.status,
                trunc(&self.text())
            )))
        }
    }
    /// Succeeds when the answer is a protocol error with this status and code.
    pub fn err(&self, status: u16, code: &str) -> Result<Value, Fail> {
        let j = self.json();
        if self.status == status && j["error"]["code"] == code {
            Ok(j)
        } else {
            Err(Fail::Fail(format!(
                "expected {status} {code}, got {}: {}",
                self.status,
                trunc(&self.text())
            )))
        }
    }
}

pub fn trunc(s: &str) -> String {
    if s.len() > 300 {
        let mut n = 300;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        format!("{}...", &s[..n])
    } else {
        s.to_owned()
    }
}

pub struct Ctx {
    pub address: String,
    pub http: reqwest::Client,
    pub discovery: Value,
    pub api: String,
    pub events: String,
    pub users: Vec<User>,
    pub ws: String,
    /// Effective capabilities of user 0 in the workspace.
    pub caps: Vec<String>,
    pub limits: Value,
    pub exhaust_rate_limit: bool,
    tag: String,
    n: AtomicU64,
}

impl Ctx {
    pub async fn init(s: &Settings) -> Result<Ctx, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let address = s.url.trim_end_matches('/').to_owned();
        let resp = http
            .get(format!("{address}/.well-known/parla"))
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("discovery: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("discovery answered {}", resp.status()));
        }
        let discovery: Value =
            serde_json::from_slice(&resp.bytes().await.map_err(|e| e.to_string())?)
                .map_err(|e| format!("discovery body: {e}"))?;
        let api = discovery["api_url"]
            .as_str()
            .ok_or("discovery has no api_url")?
            .trim_end_matches('/')
            .to_owned();
        let events = discovery["events_url"]
            .as_str()
            .unwrap_or(&api)
            .trim_end_matches('/')
            .to_owned();
        let events = if let Some(r) = events.strip_prefix("https://") {
            format!("wss://{r}")
        } else if let Some(r) = events.strip_prefix("http://") {
            format!("ws://{r}")
        } else {
            events
        };
        let mut users = Vec::new();
        let mut workspaces: Vec<Vec<String>> = Vec::new();
        for t in &s.tokens {
            let r = http
                .get(format!("{api}/v1/session"))
                .bearer_auth(t)
                .send()
                .await
                .map_err(|e| format!("session: {e}"))?;
            let st = r.status();
            let j: Value =
                serde_json::from_slice(&r.bytes().await.unwrap_or_default()).unwrap_or(Value::Null);
            if !st.is_success() {
                return Err(format!("session with a token answered {st}: {j}"));
            }
            let ids: Vec<String> = j["workspaces"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|w| w["id"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            workspaces.push(ids);
            users.push(User {
                token: t.clone(),
                id: j["user"]["id"].as_str().unwrap_or("").to_owned(),
                device_id: j["device_id"].as_str().unwrap_or("").to_owned(),
                handle: j["user"]["handle"].as_str().unwrap_or("").to_owned(),
                role: j["workspaces"][0]["role"].as_str().unwrap_or("").to_owned(),
            });
        }
        let ws = workspaces
            .first()
            .and_then(|f| {
                f.iter()
                    .find(|w| workspaces.iter().all(|o| o.contains(w)))
                    .cloned()
            })
            .ok_or("the users share no workspace")?;
        let tag = {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_micros())
                .unwrap_or(0);
            let mut n = (t % 36u128.pow(6)) as u64;
            let mut s = String::new();
            for _ in 0..6 {
                s.push(char::from_digit((n % 36) as u32, 36).unwrap());
                n /= 36;
            }
            s
        };
        let mut ctx = Ctx {
            address,
            http,
            limits: discovery["limits"].clone(),
            discovery,
            api,
            events,
            users,
            ws,
            caps: vec![],
            exhaust_rate_limit: s.exhaust_rate_limit,
            tag,
            n: AtomicU64::new(0),
        };
        let b = ctx
            .get(0, &ctx.w("/bootstrap"))
            .await
            .map_err(|e| format!("bootstrap: {e:?}"))?;
        if b.status != 200 {
            return Err(format!("bootstrap answered {}: {}", b.status, b.text()));
        }
        ctx.caps = b.json()["capabilities"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let me = b.json()["members"]
            .as_array()
            .and_then(|m| m.iter().find(|m| m["id"] == ctx.users[0].id).cloned());
        for u in 0..ctx.users.len() {
            let b = ctx
                .get(u, &ctx.w("/bootstrap"))
                .await
                .map_err(|e| format!("{e:?}"))?;
            let id = ctx.users[u].id.clone();
            if let Some(r) = b.json()["members"]
                .as_array()
                .and_then(|m| m.iter().find(|m| m["id"] == id.as_str()))
                .and_then(|m| m["role"].as_str())
            {
                ctx.users[u].role = r.to_owned();
            }
        }
        let _ = me;
        Ok(ctx)
    }

    pub fn has_cap(&self, c: &str) -> bool {
        self.caps.iter().any(|x| x == c)
    }

    pub fn limit(&self, name: &str, default: u64) -> u64 {
        self.limits[name].as_u64().unwrap_or(default)
    }

    /// `/v1/workspaces/{w}{rest}`.
    pub fn w(&self, rest: &str) -> String {
        format!("/v1/workspaces/{}{rest}", self.ws)
    }

    pub fn uid(&self, u: usize) -> &str {
        &self.users[u].id
    }

    pub fn is_admin(&self, u: usize) -> bool {
        matches!(self.users[u].role.as_str(), "owner" | "admin")
    }

    /// A fresh, valid channel name.
    pub fn uniq(&self, prefix: &str) -> String {
        let n = self.n.fetch_add(1, Ordering::SeqCst);
        format!("{prefix}-{}{n}", self.tag)
    }

    // ------------------------------------------------------------- HTTP

    pub async fn send(
        &self,
        u: Option<usize>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<R, Fail> {
        self.send_raw(
            u,
            method,
            path,
            body.map(|b| serde_json::to_vec(&b).unwrap_or_default()),
        )
        .await
    }

    pub async fn send_raw(
        &self,
        u: Option<usize>,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<R, Fail> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let mut r = self.http.request(m, format!("{}{path}", self.api));
        if let Some(u) = u {
            r = r.bearer_auth(&self.users[u].token);
        }
        if let Some(b) = body {
            r = r.header("content-type", "application/json").body(b);
        }
        let resp = r.send().await.map_err(|e| {
            let mut m = format!("{method} {path}: {e}");
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                m.push_str(&format!(": {s}"));
                src = s.source();
            }
            m
        })?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp
            .bytes()
            .await
            .map_err(|e| format!("{method} {path} body: {e}"))?
            .to_vec();
        Ok(R {
            status,
            headers,
            body,
        })
    }

    /// A call with a token that is not one of the users' (a bot's, say).
    pub async fn send_token(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<R, Fail> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let mut r = self
            .http
            .request(m, format!("{}{path}", self.api))
            .bearer_auth(token);
        if let Some(b) = body {
            r = r
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&b).unwrap_or_default());
        }
        let resp = r
            .send()
            .await
            .map_err(|e| format!("{method} {path}: {e}"))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp
            .bytes()
            .await
            .map_err(|e| format!("{method} {path} body: {e}"))?
            .to_vec();
        Ok(R {
            status,
            headers,
            body,
        })
    }

    pub async fn get(&self, u: usize, path: &str) -> Result<R, Fail> {
        self.send(Some(u), "GET", path, None).await
    }
    pub async fn delete(&self, u: usize, path: &str) -> Result<R, Fail> {
        self.send(Some(u), "DELETE", path, None).await
    }
    pub async fn post(&self, u: usize, path: &str, body: Value) -> Result<R, Fail> {
        self.send(Some(u), "POST", path, Some(body)).await
    }
    pub async fn put(&self, u: usize, path: &str, body: Value) -> Result<R, Fail> {
        self.send(Some(u), "PUT", path, Some(body)).await
    }
    pub async fn patch(&self, u: usize, path: &str, body: Value) -> Result<R, Fail> {
        self.send(Some(u), "PATCH", path, Some(body)).await
    }

    // ---------------------------------------------------------- fixtures

    /// Creates a channel owned by `owner` with `members` (user indices) in it.
    pub async fn channel(
        &self,
        owner: usize,
        kind: &str,
        members: &[usize],
    ) -> Result<String, Fail> {
        let ids: Vec<&str> = members.iter().map(|m| self.uid(*m)).collect();
        let r = self
            .post(
                owner,
                &self.w("/conversations"),
                json!({"kind": kind, "name": self.uniq("conf"), "member_ids": ids}),
            )
            .await?;
        Ok(id_of(&r.ok(201)?))
    }

    pub async fn conv(&self, u: usize, c: &str) -> Result<Value, Fail> {
        // The conversation as `u` sees it in bootstrap.
        let b = self.get(u, &self.w("/bootstrap")).await?.ok(200)?;
        b["conversations"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["id"] == c).cloned())
            .ok_or_else(|| Fail::Fail(format!("conversation {c} not in bootstrap of user {u}")))
    }

    /// Posts text and returns the message.
    pub async fn say(&self, u: usize, c: &str, text: &str) -> Result<Value, Fail> {
        self.post(
            u,
            &self.w(&format!("/conversations/{c}/messages")),
            json!({"text": text}),
        )
        .await?
        .ok(201)
    }

    pub async fn post_body(&self, u: usize, c: &str, body: Value) -> Result<R, Fail> {
        self.post(u, &self.w(&format!("/conversations/{c}/messages")), body)
            .await
    }

    pub async fn history(&self, u: usize, c: &str, query: &str) -> Result<Value, Fail> {
        self.get(u, &self.w(&format!("/conversations/{c}/messages?{query}")))
            .await?
            .ok(200)
    }

    /// The bootstrap `seq` of `u`.
    pub async fn head(&self, u: usize) -> Result<(u64, String), Fail> {
        let b = self.get(u, &self.w("/bootstrap")).await?.ok(200)?;
        Ok((
            b["seq"].as_u64().unwrap_or(0),
            b["epoch"].as_str().unwrap_or("").to_owned(),
        ))
    }

    // ---------------------------------------------------------- WebSocket

    /// Opens the event socket of user `u`.
    pub async fn connect(
        &self,
        u: usize,
        after: Option<u64>,
        epoch: Option<&str>,
    ) -> Result<Sock, Fail> {
        self.connect_with(Some(u), after, epoch).await
    }

    pub async fn connect_with(
        &self,
        u: Option<usize>,
        after: Option<u64>,
        epoch: Option<&str>,
    ) -> Result<Sock, Fail> {
        let mut q = vec![];
        if let Some(a) = after {
            q.push(format!("after={a}"));
        }
        if let Some(e) = epoch {
            q.push(format!("epoch={e}"));
        }
        let url = format!(
            "{}/v1/workspaces/{}/events{}{}",
            self.events,
            self.ws,
            if q.is_empty() { "" } else { "?" },
            q.join("&")
        );
        let mut req = url.into_client_request().map_err(|e| e.to_string())?;
        if let Some(u) = u {
            req.headers_mut().insert(
                "authorization",
                format!("Bearer {}", self.users[u].token)
                    .parse()
                    .map_err(|_| "bad token header".to_owned())?,
            );
        }
        let (s, _) = tokio::time::timeout(WAIT, tokio_tungstenite::connect_async(req))
            .await
            .map_err(|_| "socket upgrade timed out".to_owned())?
            .map_err(|e| format!("socket upgrade: {e}"))?;
        Ok(Sock { s, seen: vec![] })
    }

    /// Opens an event socket with any bearer token (load tests with many users).
    pub async fn connect_token(&self, token: &str, after: Option<u64>) -> Result<Sock, Fail> {
        let url = format!(
            "{}/v1/workspaces/{}/events{}",
            self.events,
            self.ws,
            after.map(|a| format!("?after={a}")).unwrap_or_default()
        );
        let mut req = url.into_client_request().map_err(|e| e.to_string())?;
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {token}")
                .parse()
                .map_err(|_| "bad token header".to_owned())?,
        );
        let (s, _) = tokio::time::timeout(WAIT, tokio_tungstenite::connect_async(req))
            .await
            .map_err(|_| "socket upgrade timed out".to_owned())?
            .map_err(|e| format!("socket upgrade: {e}"))?;
        Ok(Sock { s, seen: vec![] })
    }

    /// A socket that already has its `hello`, resumed at the current head.
    pub async fn live(&self, u: usize) -> Result<Sock, Fail> {
        let (seq, epoch) = self.head(u).await?;
        let mut s = self.connect(u, Some(seq), Some(&epoch)).await?;
        s.hello().await?;
        Ok(s)
    }
}

pub fn id_of(v: &Value) -> String {
    v["id"].as_str().unwrap_or("").to_owned()
}

pub fn ts_of(v: &Value) -> u64 {
    v["ts"].as_u64().unwrap_or(0)
}

/// What the next read of a socket produced.
#[derive(Debug)]
pub enum Got {
    Frame(Value),
    Close(u16),
    Timeout,
    Ended,
}

pub struct Sock {
    s: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    /// Every durable frame returned so far.
    pub seen: Vec<Value>,
}

impl Sock {
    pub async fn next(&mut self, within: Duration) -> Got {
        loop {
            match tokio::time::timeout(within, self.s.next()).await {
                Err(_) => return Got::Timeout,
                Ok(None) => return Got::Ended,
                Ok(Some(Err(_))) => return Got::Ended,
                Ok(Some(Ok(Ws::Text(t)))) => {
                    return match serde_json::from_str::<Value>(t.as_str()) {
                        Ok(v) => {
                            self.seen.push(v.clone());
                            Got::Frame(v)
                        }
                        Err(_) => Got::Ended,
                    };
                }
                Ok(Some(Ok(Ws::Close(f)))) => {
                    return Got::Close(f.map(|f| u16::from(f.code)).unwrap_or(1005));
                }
                Ok(Some(Ok(_))) => continue,
            }
        }
    }

    /// The next text frame as it came, unparsed (for load tests that only
    /// look for a marker). `None` on timeout, close or error.
    pub async fn next_text(&mut self, within: Duration) -> Option<String> {
        loop {
            match tokio::time::timeout(within, self.s.next()).await {
                Ok(Some(Ok(Ws::Text(t)))) => return Some(t.as_str().to_owned()),
                Ok(Some(Ok(Ws::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => return None,
                Ok(Some(Ok(_))) => continue,
            }
        }
    }

    /// Reads the `hello` frame.
    pub async fn hello(&mut self) -> Result<Value, Fail> {
        match self.next(WAIT).await {
            Got::Frame(v) if v["type"] == "hello" => Ok(v),
            other => Err(Fail::Fail(format!("expected hello, got {other:?}"))),
        }
    }

    /// Reads frames until `pred` accepts one.
    pub async fn wait(&mut self, mut pred: impl FnMut(&Value) -> bool) -> Result<Value, Fail> {
        let mut types = vec![];
        loop {
            match self.next(WAIT).await {
                Got::Frame(v) => {
                    if pred(&v) {
                        return Ok(v);
                    }
                    types.push(v["type"].as_str().unwrap_or("?").to_owned());
                }
                other => {
                    return Err(Fail::Fail(format!(
                        "wanted frame not delivered ({other:?}); saw {types:?}"
                    )));
                }
            }
        }
    }

    /// Waits for a frame of `ty` for which `pred` holds.
    pub async fn wait_ty(
        &mut self,
        ty: &str,
        mut pred: impl FnMut(&Value) -> bool,
    ) -> Result<Value, Fail> {
        self.wait(|v| v["type"] == ty && pred(v)).await
    }

    /// Waits for the posted message with this `ts`.
    pub async fn wait_posted(&mut self, ts: u64) -> Result<Value, Fail> {
        self.wait_ty("message_posted", |v| v["message"]["ts"] == ts)
            .await
    }

    /// Everything that arrives until the socket is quiet for [`QUIET`].
    pub async fn drain(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Got::Frame(v) = self.next(QUIET).await {
            out.push(v);
        }
        out
    }

    pub async fn send_json(&mut self, v: &Value) -> Result<(), Fail> {
        self.s
            .send(Ws::text(v.to_string()))
            .await
            .map_err(|e| Fail::Fail(format!("socket send: {e}")))
    }

    pub async fn ping(&mut self) -> Result<(), Fail> {
        self.s
            .send(Ws::Ping(vec![1, 2, 3].into()))
            .await
            .map_err(|e| Fail::Fail(format!("socket ping: {e}")))
    }

    /// Waits for a WebSocket close and returns its code.
    pub async fn closed(&mut self) -> Option<u16> {
        loop {
            match self.next(WAIT).await {
                Got::Close(c) => return Some(c),
                Got::Frame(_) => continue,
                _ => return None,
            }
        }
    }
}
