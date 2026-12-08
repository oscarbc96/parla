//! Black-box test client: starts the real server on `127.0.0.1:0` and speaks
//! HTTP (`reqwest`) and WebSocket (`tokio-tungstenite`) with `parla_protocol`
//! types. Other stages reuse it.
//!
//! ```ignore
//! let srv = TestServer::start().await;          // demo organisation, tokens alice=tok-alice ...
//! let alice = srv.client("alice").await;
//! let general = alice.conversation("general").await;
//! let m = alice.post(&general.id, "hello").await;
//! let mut ws = alice.events(Some(0), None).await;
//! ```
#![allow(dead_code, clippy::missing_panics_doc)]

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parla_protocol::{
    AroundPage, Bootstrap, Conversation, CountsEntry, DurableEvent, ErrorBody, ErrorCode, Event,
    HistoryPage, Message, Page, ServerFrame, Session, ThreadInboxItem,
};
use parla_server::{AppState, Config};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub const TIMEOUT: Duration = Duration::from_secs(5);

/// Options for [`TestServer::start_with`].
pub struct Opts {
    /// Path prefix the server is mounted under, for example `/parla`.
    pub prefix: String,
    pub tweak: Box<dyn FnOnce(&mut Config) + Send>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            prefix: String::new(),
            tweak: Box::new(|_| {}),
        }
    }
}

pub struct TestServer {
    pub dir: tempfile::TempDir,
    pub base: String,
    pub state: Arc<AppState>,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    /// The object store behind the blobs when the test is in an `s3_*` module.
    _fake_s3: Option<super::s3::FakeS3>,
    /// The throwaway database when the suite runs on PostgreSQL; dropped after the server.
    _pg: Option<super::pg::TempDb>,
}

/// The tests of the `s3_*` modules (for example `s3_files`, which includes the
/// files tests) run every server on an in-process object store, so the same
/// cases cover both blob back ends. The test harness names each test's thread
/// after the test path (`s3_files::files::...`), which selects them.
async fn s3_for_this_binary(cfg: &mut Config) -> Option<super::s3::FakeS3> {
    let thread = std::thread::current();
    if !thread.name()?.starts_with("s3_") {
        return None;
    }
    let fake = super::s3::FakeS3::start().await;
    cfg.blobs = parla_server::blob::BlobsConfig::S3(fake.config());
    Some(fake)
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_with(Opts::default()).await
    }

    pub async fn start_with(opts: Opts) -> Self {
        Self::start_inner(opts, None).await
    }

    /// [`start_with`](Self::start_with) with a controllable clock.
    pub async fn start_full(
        opts: Opts,
        clock: Option<Arc<parla_server::store::ManualClock>>,
    ) -> Self {
        Self::start_inner(opts, clock).await
    }

    /// A server whose store and timers read `clock`; advance it with
    /// [`TestServer::advance`].
    pub async fn start_clocked(clock: Arc<parla_server::store::ManualClock>) -> Self {
        Self::start_inner(Opts::default(), Some(clock)).await
    }

    /// [`start_clocked`](Self::start_clocked) with options.
    pub async fn start_with_clock(
        clock: Arc<parla_server::store::ManualClock>,
        opts: Opts,
    ) -> Self {
        Self::start_inner(opts, Some(clock)).await
    }

    async fn start_inner(opts: Opts, clock: Option<Arc<parla_server::store::ManualClock>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}{}", opts.prefix);
        let mut cfg = Config::new(&base, dir.path());
        cfg.dev_tokens = ["alice", "bob", "carol"]
            .iter()
            .map(|h| (format!("tok-{h}"), (*h).to_owned()))
            .collect();
        cfg.seed_demo = true;
        let fake_s3 = s3_for_this_binary(&mut cfg).await;
        (opts.tweak)(&mut cfg);
        let pgdb = super::pg::select_backend(&mut cfg);
        let state = match clock {
            Some(c) => AppState::open_with_clock(cfg, c).expect("open state"),
            None => AppState::open(cfg).expect("open state"),
        };
        let (tx, rx) = oneshot::channel::<()>();
        let st = state.clone();
        let task = tokio::spawn(async move {
            parla_server::serve_with_shutdown(listener, st, async {
                let _ = rx.await;
            })
            .await
        });
        Self {
            dir,
            base,
            state,
            shutdown: Some(tx),
            task: Some(task),
            _fake_s3: fake_s3,
            _pg: pgdb,
        }
    }

    /// A server assembled by `configure` from [`parla_server::Server::builder`]
    /// (dev tokens alice, bob and carol, demo organisation, like
    /// [`start`](Self::start)); the seam tests use it to swap parts.
    pub async fn start_built(
        tweak: impl FnOnce(&mut Config),
        configure: impl FnOnce(parla_server::ServerBuilder) -> parla_server::ServerBuilder,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let mut cfg = Config::new(&base, dir.path());
        cfg.dev_tokens = ["alice", "bob", "carol"]
            .iter()
            .map(|h| (format!("tok-{h}"), (*h).to_owned()))
            .collect();
        cfg.seed_demo = true;
        let fake_s3 = s3_for_this_binary(&mut cfg).await;
        tweak(&mut cfg);
        let pgdb = super::pg::select_backend(&mut cfg);
        let server = configure(parla_server::Server::builder(cfg))
            .build()
            .expect("build server");
        let state = server.state().clone();
        let (tx, rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .serve_with_shutdown(listener, async {
                    let _ = rx.await;
                })
                .await
        });
        Self {
            dir,
            base,
            state,
            shutdown: Some(tx),
            task: Some(task),
            _fake_s3: fake_s3,
            _pg: pgdb,
        }
    }

    /// The storage of the organisation (for tests that reach behind the API).
    pub fn storage(&self) -> Arc<dyn parla_server::store::Storage> {
        self.state.resolver.resolve(None, "/").expect("org").storage
    }

    pub async fn client(&self, handle: &str) -> Client {
        Client::new(&self.base, &format!("tok-{handle}")).await
    }

    /// A client with a token the server does not know.
    /// The throwaway PostgreSQL database this server runs on, when the suite
    /// runs on PostgreSQL.
    pub fn pg_db(&self) -> Option<&super::pg::TempDb> {
        self._pg.as_ref()
    }

    pub fn stranger(&self) -> Client {
        Client::raw(&self.base, "tok-nobody")
    }

    /// Graceful shutdown; returns when the server has stopped.
    pub async fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.task.take() {
            let _ = tokio::time::timeout(TIMEOUT, t).await;
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

/// A raw HTTP answer.
pub struct Resp {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn typed<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("bad body ({e}): {}", String::from_utf8_lossy(&self.body)))
    }
    pub fn error(&self) -> ErrorBody {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "not an error body ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }
    /// Asserts the status and the error code of the body.
    pub fn expect_error(&self, status: u16, code: ErrorCode) -> ErrorBody {
        assert_eq!(
            self.status,
            status,
            "body: {}",
            String::from_utf8_lossy(&self.body)
        );
        let e = self.error();
        assert_eq!(e.error.code, code);
        e
    }
    pub fn expect(&self, status: u16) -> &Self {
        assert_eq!(
            self.status,
            status,
            "body: {}",
            String::from_utf8_lossy(&self.body)
        );
        self
    }
}

#[derive(Clone)]
pub struct Client {
    pub http: reqwest::Client,
    pub base: String,
    pub token: String,
    /// Workspace id of the first workspace of the session (empty before `new`).
    pub ws: String,
    pub user_id: String,
}

impl Client {
    pub fn raw(base: &str, token: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            ws: String::new(),
            user_id: String::new(),
        }
    }

    /// Authenticated client with its session loaded.
    pub async fn new(base: &str, token: &str) -> Self {
        let mut c = Self::raw(base, token);
        let s: Session = c.get("/v1/session").await.expect(200).typed();
        c.ws = s.workspaces[0].id.clone();
        c.user_id = s.user.id;
        c
    }

    pub fn without_token(&self) -> Self {
        Self {
            token: String::new(),
            ..self.clone()
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// `path` relative to `/v1/workspaces/{ws}`.
    pub fn wpath(&self, rest: &str) -> String {
        format!("/v1/workspaces/{}{rest}", self.ws)
    }

    pub async fn send(&self, method: reqwest::Method, path: &str, body: Option<Vec<u8>>) -> Resp {
        let mut r = self.http.request(method, self.url(path));
        if !self.token.is_empty() {
            r = r.bearer_auth(&self.token);
        }
        if let Some(b) = body {
            r = r.header("content-type", "application/json").body(b);
        }
        let resp = r.send().await.expect("request");
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.bytes().await.expect("body").to_vec();
        Resp {
            status,
            headers,
            body,
        }
    }

    pub async fn get(&self, path: &str) -> Resp {
        self.send(reqwest::Method::GET, path, None).await
    }
    pub async fn delete(&self, path: &str) -> Resp {
        self.send(reqwest::Method::DELETE, path, None).await
    }
    pub async fn post_json(&self, path: &str, body: &Value) -> Resp {
        self.send(
            reqwest::Method::POST,
            path,
            Some(serde_json::to_vec(body).unwrap()),
        )
        .await
    }
    pub async fn patch_json(&self, path: &str, body: &Value) -> Resp {
        self.send(
            reqwest::Method::PATCH,
            path,
            Some(serde_json::to_vec(body).unwrap()),
        )
        .await
    }
    pub async fn post_raw(&self, path: &str, body: Vec<u8>) -> Resp {
        self.send(reqwest::Method::POST, path, Some(body)).await
    }

    // ---- typed helpers ----

    pub async fn bootstrap(&self) -> Bootstrap {
        self.get(&self.wpath("/bootstrap"))
            .await
            .expect(200)
            .typed()
    }

    pub async fn conversation(&self, name: &str) -> Conversation {
        let b = self.bootstrap().await;
        b.conversations
            .into_iter()
            .find(|c| c.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no conversation {name}"))
    }

    pub async fn joinable(&self) -> Vec<Conversation> {
        self.get(&self.wpath("/conversations?filter=joinable"))
            .await
            .expect(200)
            .typed::<Page<Conversation>>()
            .items
    }

    pub async fn create_channel(&self, name: &str, kind: &str, members: &[&str]) -> Conversation {
        self.post_json(
            &self.wpath("/conversations"),
            &json!({"kind": kind, "name": name, "member_ids": members}),
        )
        .await
        .expect(201)
        .typed()
    }

    pub async fn post_resp(&self, conv: &str, body: &Value) -> Resp {
        self.post_json(
            &self.wpath(&format!("/conversations/{conv}/messages")),
            body,
        )
        .await
    }

    pub async fn post(&self, conv: &str, text: &str) -> Message {
        self.post_resp(conv, &json!({"text": text}))
            .await
            .expect(201)
            .typed()
    }

    pub async fn history(&self, conv: &str, query: &str) -> HistoryPage {
        self.get(&self.wpath(&format!("/conversations/{conv}/messages?{query}")))
            .await
            .expect(200)
            .typed()
    }

    pub async fn around(&self, conv: &str, query: &str) -> AroundPage {
        self.get(&self.wpath(&format!("/conversations/{conv}/messages?{query}")))
            .await
            .expect(200)
            .typed()
    }

    pub async fn message(&self, conv: &str, ts: u64) -> Message {
        self.get(&self.wpath(&format!("/conversations/{conv}/messages/{ts}")))
            .await
            .expect(200)
            .typed()
    }

    pub async fn edit_resp(&self, conv: &str, ts: u64, body: &Value) -> Resp {
        self.patch_json(
            &self.wpath(&format!("/conversations/{conv}/messages/{ts}")),
            body,
        )
        .await
    }

    pub async fn delete_message(&self, conv: &str, ts: u64) -> Resp {
        self.delete(&self.wpath(&format!("/conversations/{conv}/messages/{ts}")))
            .await
    }

    // ---- threads ----

    pub async fn reply_resp(&self, conv: &str, root: u64, text: &str) -> Resp {
        self.post_resp(conv, &json!({"text": text, "thread_root": root}))
            .await
    }

    pub async fn reply(&self, conv: &str, root: u64, text: &str) -> Message {
        self.reply_resp(conv, root, text).await.expect(201).typed()
    }

    pub async fn thread(&self, conv: &str, root: u64) -> HistoryPage {
        self.get(&self.wpath(&format!("/conversations/{conv}/threads/{root}")))
            .await
            .expect(200)
            .typed()
    }

    pub async fn follow(&self, conv: &str, root: u64) -> Resp {
        self.send(
            reqwest::Method::PUT,
            &self.wpath(&format!("/conversations/{conv}/threads/{root}/follow")),
            None,
        )
        .await
    }

    pub async fn unfollow(&self, conv: &str, root: u64) -> Resp {
        self.delete(&self.wpath(&format!("/conversations/{conv}/threads/{root}/follow")))
            .await
    }

    pub async fn read_thread(&self, conv: &str, root: u64, ts: u64) -> Resp {
        self.post_json(
            &self.wpath(&format!("/conversations/{conv}/threads/{root}/read")),
            &json!({"ts": ts}),
        )
        .await
    }

    pub async fn inbox_resp(&self, query: &str) -> Resp {
        self.get(&self.wpath(&format!("/threads?{query}"))).await
    }

    pub async fn inbox(&self, query: &str) -> Page<ThreadInboxItem> {
        self.inbox_resp(query).await.expect(200).typed()
    }

    // ---- reactions ----

    /// `emoji` is sent percent-encoded, as the protocol says.
    pub async fn react(&self, conv: &str, ts: u64, emoji: &str) -> Resp {
        self.send(
            reqwest::Method::PUT,
            &self.wpath(&format!(
                "/conversations/{conv}/messages/{ts}/reactions/{}",
                parla_protocol::encode_emoji(emoji)
            )),
            None,
        )
        .await
    }

    pub async fn unreact(&self, conv: &str, ts: u64, emoji: &str) -> Resp {
        self.delete(&self.wpath(&format!(
            "/conversations/{conv}/messages/{ts}/reactions/{}",
            parla_protocol::encode_emoji(emoji)
        )))
        .await
    }

    // ---- read state, prefs ----

    pub async fn mark_read(&self, conv: &str, ts: u64) -> Resp {
        self.post_json(
            &self.wpath(&format!("/conversations/{conv}/read")),
            &json!({"ts": ts}),
        )
        .await
    }

    pub async fn counts(&self) -> Vec<CountsEntry> {
        self.get(&self.wpath("/counts")).await.expect(200).typed()
    }

    pub async fn conversation_by_id(&self, id: &str) -> Conversation {
        self.bootstrap()
            .await
            .conversations
            .into_iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("no conversation {id}"))
    }

    pub async fn put_prefs(&self, conv: &str, body: &Value) -> Resp {
        self.send(
            reqwest::Method::PUT,
            &self.wpath(&format!("/conversations/{conv}/prefs")),
            Some(serde_json::to_vec(body).unwrap()),
        )
        .await
    }

    /// Posts a rich-text paragraph made of `inlines` (JSON inline objects).
    pub async fn post_inlines(&self, conv: &str, inlines: Value) -> Message {
        self.post_resp(conv, &rich(inlines))
            .await
            .expect(201)
            .typed()
    }

    pub async fn members_of(&self, conv: &str) -> Vec<String> {
        self.get(&self.wpath(&format!("/conversations/{conv}/members")))
            .await
            .expect(200)
            .typed::<Page<String>>()
            .items
    }

    /// Opens the event socket. `after` and `epoch` are sent when given.
    pub async fn events(&self, after: Option<u64>, epoch: Option<&str>) -> Events {
        self.try_events(after, epoch).await.expect("socket opens")
    }

    pub async fn try_events(
        &self,
        after: Option<u64>,
        epoch: Option<&str>,
    ) -> Result<Events, tokio_tungstenite::tungstenite::Error> {
        let mut q = vec![];
        if let Some(a) = after {
            q.push(format!("after={a}"));
        }
        if let Some(e) = epoch {
            q.push(format!("epoch={e}"));
        }
        let url = format!(
            "{}{}{}{}",
            self.base.replacen("http", "ws", 1),
            format_args!("/v1/workspaces/{}/events", self.ws),
            if q.is_empty() { "" } else { "?" },
            q.join("&")
        );
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = url.into_client_request().unwrap();
        if !self.token.is_empty() {
            req.headers_mut().insert(
                "authorization",
                format!("Bearer {}", self.token).parse().unwrap(),
            );
        }
        let (s, _) = tokio_tungstenite::connect_async(req).await?;
        Ok(Events { s })
    }
}

/// A `{ "content": ... }` request body with one paragraph of `inlines`.
pub fn rich(inlines: Value) -> Value {
    json!({"content": {"blocks": [{"type": "paragraph", "inlines": inlines}]}})
}

pub fn text_inline(t: &str) -> Value {
    json!({"type": "text", "text": t})
}

pub fn user_inline(id: &str) -> Value {
    json!({"type": "user", "id": id})
}

pub fn broadcast_inline(scope: &str) -> Value {
    json!({"type": "broadcast", "scope": scope})
}

/// The `type` of an event as it appears on the wire.
pub fn event_type(e: &Event) -> String {
    serde_json::to_value(e).unwrap()["type"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The events of one type, in order.
pub fn of_type<'a>(events: &'a [DurableEvent], ty: &str) -> Vec<&'a Event> {
    events
        .iter()
        .map(|e| &e.event)
        .filter(|e| event_type(e) == ty)
        .collect()
}

/// What a socket read produced.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Got {
    Frame(ServerFrame),
    Ping,
    Close(Option<u16>),
    Timeout,
    Eof,
}

pub struct Events {
    pub s: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Events {
    pub async fn next(&mut self, within: Duration) -> Got {
        loop {
            match tokio::time::timeout(within, self.s.next()).await {
                Err(_) => return Got::Timeout,
                Ok(None) => return Got::Eof,
                Ok(Some(Err(_))) => return Got::Eof,
                Ok(Some(Ok(Ws::Text(t)))) => {
                    return Got::Frame(
                        serde_json::from_str(t.as_str())
                            .unwrap_or_else(|e| panic!("bad frame ({e}): {t}")),
                    );
                }
                Ok(Some(Ok(Ws::Ping(_)))) => return Got::Ping,
                Ok(Some(Ok(Ws::Close(c)))) => return Got::Close(c.map(|c| u16::from(c.code))),
                Ok(Some(Ok(_))) => continue,
            }
        }
    }

    /// The next frame; panics on anything else.
    pub async fn frame(&mut self) -> ServerFrame {
        match self.next(TIMEOUT).await {
            Got::Frame(f) => f,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    /// The `hello` frame (first frame of every socket): `(seq, epoch)`.
    pub async fn hello(&mut self) -> (u64, String) {
        match self.frame().await {
            ServerFrame::Hello { seq, epoch } => (seq, epoch),
            f => panic!("expected hello, got {f:?}"),
        }
    }

    /// The next durable event.
    pub async fn event(&mut self) -> parla_protocol::DurableEvent {
        match self.frame().await {
            ServerFrame::Event(e) => e,
            f => panic!("expected an event, got {f:?}"),
        }
    }

    /// Reads frames until `quiet` passes without one; returns the events seen.
    pub async fn drain_events(&mut self, quiet: Duration) -> Vec<parla_protocol::DurableEvent> {
        let mut out = vec![];
        while let Got::Frame(f) = self.next(quiet).await {
            if let ServerFrame::Event(e) = f {
                out.push(e);
            }
        }
        out
    }

    /// Everything that arrives until the socket is quiet for 300 ms.
    pub async fn settle(&mut self) -> Vec<DurableEvent> {
        self.drain_events(Duration::from_millis(300)).await
    }

    /// Waits for the close frame and returns its code.
    pub async fn close_code(&mut self) -> Option<u16> {
        self.close_code_within(TIMEOUT).await
    }

    /// [`close_code`](Self::close_code) with a longer deadline for a loaded
    /// machine.
    pub async fn close_code_within(&mut self, within: Duration) -> Option<u16> {
        loop {
            match self.next(within).await {
                Got::Close(c) => return c,
                Got::Frame(_) | Got::Ping => continue,
                Got::Eof => return None,
                Got::Timeout => panic!("no close frame"),
            }
        }
    }

    pub async fn send_text(&mut self, text: &str) {
        self.s.send(Ws::Text(text.into())).await.unwrap();
    }
}
