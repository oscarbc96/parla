//! End to end: the client's `native` provider against a real `parla-server`
//! process (protocol version 1 over HTTP and WebSocket on `127.0.0.1`).
//!
//! The server is the binary named by `PARLA_SERVER_BIN`; without that variable
//! every test prints why and returns. `mise run test:server-e2e` builds the
//! binary and sets it.
#![allow(clippy::missing_panics_doc)]

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use domain::{
    Block, ChatProvider, ClientMsgId, ComposedSpan, ComposedText, ConversationId, ConversationKind,
    ExtKind, Inline, Message, MessageId, MessageTs, ProviderError, ProviderEvent, ProviderFactory,
    SavedChange, SavedFilter, UserId,
};
use futures::StreamExt;
use futures::stream::BoxStream;
use native::{NativeAccount, NativeFactory};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(15);
const READY: Duration = Duration::from_secs(20);

type Events = BoxStream<'static, ProviderEvent>;

fn server_bin() -> Option<PathBuf> {
    match std::env::var("PARLA_SERVER_BIN") {
        Ok(path) if !path.trim().is_empty() => Some(PathBuf::from(path)),
        _ => {
            eprintln!("skipped: PARLA_SERVER_BIN is not set");
            None
        }
    }
}

fn free_addr() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
    listener.local_addr().unwrap()
}

fn free_port() -> u16 {
    free_addr().port()
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .expect("a free loopback UDP port")
        .local_addr()
        .unwrap()
        .port()
}

#[derive(Default)]
struct SrvOpts {
    media: bool,
    /// The server's own media relay (WebSocket on the main listener).
    relay: bool,
    /// The relay's WebTransport listener, with a certificate made here.
    webtransport: bool,
    access_ttl_s: Option<u64>,
    /// The relay's cap on cameras on at once in a call.
    max_video: Option<u32>,
}

struct Srv {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    bin: PathBuf,
    opts: SrvOpts,
    /// The certificate the relay's WebTransport listener shows, in DER: what
    /// the client trusts instead of the system roots. Only the relay-call
    /// tests read it, and those wait for the client's relay call engine.
    #[allow(dead_code)]
    wt_cert: Option<Vec<u8>>,
    /// The UDP port that listener bound.
    wt_port: Option<u16>,
    child: Option<Child>,
}

impl Srv {
    async fn start() -> Option<Srv> {
        Self::start_with(SrvOpts::default()).await
    }

    /// A server with a media server configured, as calls need.
    async fn start_media() -> Option<Srv> {
        Self::start_with(SrvOpts {
            media: true,
            ..SrvOpts::default()
        })
        .await
    }

    /// A server whose access tokens live one second.
    async fn start_short_tokens() -> Option<Srv> {
        Self::start_with(SrvOpts {
            access_ttl_s: Some(1),
            ..SrvOpts::default()
        })
        .await
    }

    async fn start_with(opts: SrvOpts) -> Option<Srv> {
        let bin = server_bin()?;
        let dir = tempfile::tempdir().unwrap();
        let (wt_cert, wt_port) = if opts.webtransport {
            let rcgen::CertifiedKey { cert, signing_key } =
                rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()])
                    .expect("a certificate made in the test");
            std::fs::write(dir.path().join("wt-cert.pem"), cert.pem()).unwrap();
            std::fs::write(dir.path().join("wt-key.pem"), signing_key.serialize_pem()).unwrap();
            (Some(cert.der().as_ref().to_vec()), Some(free_udp_port()))
        } else {
            (None, None)
        };
        let mut srv = Srv {
            dir,
            addr: free_addr(),
            bin,
            opts,
            wt_cert,
            wt_port,
            child: None,
        };
        srv.boot().await;
        Some(srv)
    }

    fn configure(&self, cmd: &mut Command) {
        cmd.env("PARLA_SERVER_ADDR", self.addr.to_string())
            .env("PARLA_SERVER_DATA_DIR", self.dir.path())
            .env("PARLA_SERVER_PUBLIC_URL", format!("http://{}", self.addr))
            .env(
                "PARLA_SERVER_DEV_TOKENS",
                "alice=tok-alice,bob=tok-bob,carol=tok-carol",
            )
            .env("PARLA_SERVER_DRAIN_SECONDS", "1")
            .env("PARLA_SERVER_LOG_LEVEL", "error");
        if self.opts.media {
            cmd.env("PARLA_SERVER_MEDIA_URL", "wss://media.example.org")
                .env("PARLA_SERVER_MEDIA_KEY", "k".repeat(32))
                .env("PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS", "300");
        }
        if self.opts.relay {
            cmd.env("PARLA_SERVER_MEDIA_RELAY", "true");
        }
        if let Some(n) = self.opts.max_video {
            cmd.env("PARLA_SERVER_MEDIA_MAX_VIDEO_SENDERS", n.to_string());
        }
        if self.opts.webtransport {
            cmd.env(
                "PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN",
                format!("127.0.0.1:{}", self.wt_port.expect("a UDP port")),
            )
            .env(
                "PARLA_SERVER_MEDIA_TLS_CERT_FILE",
                self.dir.path().join("wt-cert.pem"),
            )
            .env(
                "PARLA_SERVER_MEDIA_TLS_KEY_FILE",
                self.dir.path().join("wt-key.pem"),
            );
        }
        if let Some(ttl) = self.opts.access_ttl_s {
            cmd.env(
                "PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS",
                ttl.to_string(),
            );
        }
    }

    async fn boot(&mut self) {
        let mut cmd = Command::new(&self.bin);
        cmd.stdout(Stdio::null()).stderr(Stdio::inherit());
        self.configure(&mut cmd);
        let child = cmd.spawn().expect("the parla-server binary starts");
        self.child = Some(child);
        self.wait_ready().await;
    }

    /// Waits until the discovery document answers: the server is up.
    async fn wait_ready(&self) {
        let url = format!("http://{}/.well-known/parla", self.addr);
        let http = reqwest::Client::new();
        let deadline = Instant::now() + READY;
        loop {
            if let Ok(r) = http.get(&url).send().await
                && r.status().is_success()
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the server did not answer on {url}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Stops the server and starts it again on the same address and data.
    async fn restart(&mut self) {
        self.stop().await;
        self.boot().await;
    }

    /// Gives a seeded user a password with the server's own admin command.
    async fn give_password(&mut self, who: &str, password: &str) {
        self.stop().await;
        let file = self.dir.path().join("test-password");
        std::fs::write(&file, password).unwrap();
        let status = Command::new(&self.bin)
            .arg("admin")
            .arg("reset-password")
            .arg(who)
            .arg("--password-file")
            .arg(&file)
            .env("PARLA_SERVER_DATA_DIR", self.dir.path())
            .env("PARLA_SERVER_LOG_LEVEL", "error")
            .status()
            .expect("the admin command runs");
        assert!(status.success(), "admin reset-password {who}");
        self.boot().await;
    }

    fn account(&self, who: &str) -> NativeAccount {
        NativeAccount::with_token(
            WorkspaceKey::new("native", "demo"),
            self.addr.to_string(),
            format!("tok-{who}"),
        )
    }

    async fn try_provider(&self, who: &str) -> Result<Arc<dyn ChatProvider>, ProviderError> {
        let a = self.account(who);
        let key = a.key.clone();
        NativeFactory::new(tokio::runtime::Handle::current(), vec![a])
            .start(&key)
            .await
    }

    async fn provider(&self, who: &str) -> Arc<dyn ChatProvider> {
        self.try_provider(who).await.expect("provider starts")
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The next event matching `want`, skipping the others.
async fn next<F: FnMut(&ProviderEvent) -> bool>(ev: &mut Events, mut want: F) -> ProviderEvent {
    tokio::time::timeout(WAIT, async {
        loop {
            let e = ev.next().await.expect("event stream ended");
            if want(&e) {
                return e;
            }
        }
    })
    .await
    .expect("timed out waiting for an event")
}

async fn connected(ev: &mut Events) -> ProviderEvent {
    next(ev, |e| matches!(e, ProviderEvent::Connected { .. })).await
}

async fn posted(ev: &mut Events, text: &str) -> Message {
    match next(
        ev,
        |e| matches!(e, ProviderEvent::MessagePosted(m) if &*m.text == text),
    )
    .await
    {
        ProviderEvent::MessagePosted(m) => m,
        _ => unreachable!(),
    }
}

/// True when no event matching `want` arrives within a short quiet period.
async fn none_within<F: FnMut(&ProviderEvent) -> bool>(ev: &mut Events, mut want: F) -> bool {
    let found = tokio::time::timeout(Duration::from_millis(400), async {
        while let Some(e) = ev.next().await {
            if want(&e) {
                return true;
            }
        }
        false
    })
    .await;
    !matches!(found, Ok(true))
}

fn cm() -> ClientMsgId {
    ClientMsgId(uuid_like().into())
}

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    format!("cm-{}", N.fetch_add(1, Ordering::Relaxed))
}

async fn conv(p: &Arc<dyn ChatProvider>, name: &str) -> ConversationId {
    let b = p.bootstrap().await.unwrap();
    b.conversations
        .iter()
        .find(|c| &*c.name == name)
        .unwrap_or_else(|| panic!("no conversation {name}"))
        .id
        .clone()
}

async fn user(p: &Arc<dyn ChatProvider>, handle: &str) -> UserId {
    let b = p.bootstrap().await.unwrap();
    b.members
        .iter()
        .find(|m| &*m.handle == handle)
        .unwrap_or_else(|| panic!("no member {handle}"))
        .id
        .clone()
}

fn texts(ms: &[Message]) -> Vec<String> {
    ms.iter().map(|m| m.text.to_string()).collect()
}

#[tokio::test]
async fn bootstrap_lists_the_demo_workspace() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let b = alice.bootstrap().await.unwrap();
    assert_eq!(&*b.workspace_name, "Demo");
    let handles: Vec<&str> = b.members.iter().map(|m| &*m.handle).collect();
    for h in ["alice", "bob", "carol"] {
        assert!(handles.contains(&h), "{handles:?}");
    }
    let me = b.members.iter().find(|m| m.id == b.self_user).unwrap();
    assert_eq!(&*me.handle, "alice");
    let names: Vec<&str> = b.conversations.iter().map(|c| &*c.name).collect();
    assert!(
        names.contains(&"general") && names.contains(&"leads"),
        "{names:?}"
    );
    let general = b
        .conversations
        .iter()
        .find(|c| &*c.name == "general")
        .unwrap();
    assert_eq!(general.kind, ConversationKind::Channel);
    assert!(general.is_member && general.is_open && !general.is_archived);
    assert!(general.latest.is_some());
    let leads = b
        .conversations
        .iter()
        .find(|c| &*c.name == "leads")
        .unwrap();
    assert_eq!(leads.kind, ConversationKind::PrivateChannel);
    assert!(
        b.conversations
            .iter()
            .any(|c| c.kind == ConversationKind::Direct && c.peer.is_some())
    );
    let caps = alice.capabilities();
    assert!(caps.threads && caps.edit && caps.delete && caps.open_direct);
    assert!(caps.read_state, "the read marker route is always driven");
    // Counts come from the same read state.
    let counts = alice.counts().await.unwrap();
    assert!(
        counts
            .iter()
            .any(|c| c.conversation == general.id && c.latest == general.latest)
    );
}

#[tokio::test]
async fn bad_token_is_a_session_error_and_other_features_are_unsupported() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let err = srv.try_provider("nobody").await.err().unwrap();
    assert_eq!(err, ProviderError::SessionExpired);
    let alice = srv.provider("alice").await;
    let general = conv(&alice, "general").await;
    let id = MessageId {
        conversation: general,
        ts: MessageTs("1.000001".into()),
    };
    let _ = id;
    // This server has no media server, so it offers no calls.
    let live_calls = alice.live_calls().await;
    assert!(matches!(live_calls, Err(ProviderError::Unsupported)));
    assert!(!alice.capabilities().live_calls && !alice.capabilities().call_surface);
}

#[tokio::test]
async fn send_reaches_the_other_user_and_histories_agree() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;

    let sent = alice.send(&general, "hello bob", None, cm()).await.unwrap();
    let got = posted(&mut bob_ev, "hello bob").await;
    assert_eq!(got.id, sent.id);
    assert_eq!(got.author, sent.author);
    assert!(got.thread_root.is_none());

    let (ha, hb) = (
        alice.history(&general, None, 50).await.unwrap(),
        bob.history(&general, None, 50).await.unwrap(),
    );
    assert_eq!(texts(&ha.messages), texts(&hb.messages));
    assert_eq!(ha.messages[0].id, sent.id, "newest first");
    assert_eq!(
        ha.messages.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
        hb.messages.iter().map(|m| m.id.clone()).collect::<Vec<_>>()
    );
    let one = bob.message(&sent.id).await.unwrap();
    assert_eq!(&*one.text, "hello bob");
}

#[tokio::test]
async fn retry_with_the_same_client_msg_id_posts_once() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let general = conv(&alice, "general").await;
    let id = cm();
    let first = alice
        .send(&general, "once", None, id.clone())
        .await
        .unwrap();
    let again = alice
        .send(&general, "once", None, id.clone())
        .await
        .unwrap();
    assert_eq!(first.id, again.id);
    assert_eq!(first.client_msg_id, Some(id));
    let h = alice.history(&general, None, 50).await.unwrap();
    assert_eq!(
        texts(&h.messages).iter().filter(|t| *t == "once").count(),
        1
    );
}

#[tokio::test]
async fn edit_and_delete_propagate_and_a_non_author_delete_is_refused() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;

    let m = alice.send(&general, "draft", None, cm()).await.unwrap();
    posted(&mut bob_ev, "draft").await;
    alice.edit(&m.id, "final").await.unwrap();
    let updated = match next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::MessageUpdated(u) if u.id == m.id),
    )
    .await
    {
        ProviderEvent::MessageUpdated(u) => u,
        _ => unreachable!(),
    };
    assert_eq!(&*updated.text, "final");
    assert!(updated.edited.is_some());
    assert_eq!(&*bob.message(&m.id).await.unwrap().text, "final");

    // Bob cannot edit or delete Alice's message.
    assert!(matches!(
        bob.delete(&m.id).await,
        Err(ProviderError::NotAllowed(_))
    ));
    assert!(matches!(
        bob.edit(&m.id, "mine now").await,
        Err(ProviderError::NotAllowed(_))
    ));
    assert_eq!(&*alice.message(&m.id).await.unwrap().text, "final");

    alice.delete(&m.id).await.unwrap();
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::MessageDeleted(_))
    })
    .await
    {
        ProviderEvent::MessageDeleted(id) => assert_eq!(id, m.id),
        _ => unreachable!(),
    }
    let h = bob.history(&general, None, 50).await.unwrap();
    assert!(!texts(&h.messages).contains(&"final".to_owned()));
}

#[tokio::test]
async fn thread_reply_and_replies() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;

    let root = alice.send(&general, "root", None, cm()).await.unwrap();
    posted(&mut bob_ev, "root").await;
    let r1 = bob
        .reply(&general, &root.id.ts, "first reply", false, cm())
        .await
        .unwrap();
    let r2 = alice
        .reply(&general, &root.id.ts, "second reply", false, cm())
        .await
        .unwrap();
    assert_eq!(r1.thread_root.as_ref(), Some(&root.id.ts));

    let thread = match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::ThreadUpdated { reply_count: 2, .. })
    })
    .await
    {
        ProviderEvent::ThreadUpdated {
            root: r,
            reply_count,
            reply_users,
            ..
        } => {
            assert_eq!(r, root.id);
            assert_eq!(reply_count, 2);
            assert_eq!(reply_users.len(), 2);
            r
        }
        _ => unreachable!(),
    };
    assert_eq!(thread, root.id);

    let page = alice
        .replies(&general, &root.id.ts, None, 50)
        .await
        .unwrap();
    assert_eq!(
        texts(&page.messages),
        ["root", "first reply", "second reply"]
    );
    let tail = alice
        .replies(&general, &root.id.ts, Some(r1.id.ts.clone()), 50)
        .await
        .unwrap();
    assert_eq!(texts(&tail.messages), ["second reply"]);
    assert_eq!(tail.messages[0].id, r2.id);
    // Thread replies stay out of the channel history.
    let h = alice.history(&general, None, 50).await.unwrap();
    assert!(!texts(&h.messages).contains(&"first reply".to_owned()));
    let root_now = alice.message(&root.id).await.unwrap();
    assert_eq!(root_now.reply_count, 2);
}

#[tokio::test]
async fn mark_read_shows_in_a_fresh_bootstrap_and_on_other_devices() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let m = alice
        .send(&general, "unread for bob", None, cm())
        .await
        .unwrap();

    let b = bob.bootstrap().await.unwrap();
    let c = b.conversations.iter().find(|c| c.id == general).unwrap();
    assert!(c.unread, "bob has not read it");
    assert_eq!(c.latest.as_ref(), Some(&m.id.ts));

    let bob2 = srv.provider("bob").await;
    bob2.bootstrap().await.unwrap();
    let mut other_device = bob2.events();
    connected(&mut other_device).await;
    bob.mark_read(&general, &m.id.ts).await.unwrap();
    match next(&mut other_device, |e| {
        matches!(e, ProviderEvent::ReadMarker { .. })
    })
    .await
    {
        ProviderEvent::ReadMarker { conversation, ts } => {
            assert_eq!(conversation, general);
            assert_eq!(ts, m.id.ts);
        }
        _ => unreachable!(),
    }

    let b = bob.bootstrap().await.unwrap();
    let c = b.conversations.iter().find(|c| c.id == general).unwrap();
    assert_eq!(c.last_read.as_ref(), Some(&m.id.ts));
    assert!(!c.unread);
    let counts = bob.counts().await.unwrap();
    assert!(
        counts
            .iter()
            .any(|k| k.conversation == general && !k.unread)
    );
}

#[tokio::test]
async fn resume_after_dropping_the_stream_delivers_missed_events_once() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();

    let mut ev = bob.events();
    connected(&mut ev).await;
    alice.send(&general, "m1", None, cm()).await.unwrap();
    posted(&mut ev, "m1").await;
    drop(ev);

    for t in ["m2", "m3", "m4"] {
        alice.send(&general, t, None, cm()).await.unwrap();
    }
    let mut ev = bob.events();
    let mut seen = Vec::new();
    while seen.len() < 3 {
        let m = match next(&mut ev, |e| matches!(e, ProviderEvent::MessagePosted(_))).await {
            ProviderEvent::MessagePosted(m) => m,
            _ => unreachable!(),
        };
        seen.push(m.text.to_string());
    }
    assert_eq!(
        seen,
        ["m2", "m3", "m4"],
        "missed events, in order, no m1 again"
    );
    alice.send(&general, "m5", None, cm()).await.unwrap();
    assert_eq!(&*posted(&mut ev, "m5").await.text, "m5");
    assert!(none_within(&mut ev, |e| matches!(e, ProviderEvent::MessagePosted(m) if matches!(&*m.text, "m1" | "m2" | "m3" | "m4"))).await);
}

#[tokio::test]
async fn a_private_conversation_is_isolated() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, carol) = (srv.provider("alice").await, srv.provider("carol").await);
    let leads = conv(&alice, "leads").await;
    let general = conv(&alice, "general").await;
    let cb = carol.bootstrap().await.unwrap();
    assert!(
        !cb.conversations.iter().any(|c| c.id == leads),
        "carol never sees it listed"
    );
    let mut carol_ev = carol.events();
    connected(&mut carol_ev).await;

    alice.send(&leads, "secret plan", None, cm()).await.unwrap();
    alice
        .send(&general, "public note", None, cm())
        .await
        .unwrap();
    // The first message Carol receives is the public one.
    let m = posted(&mut carol_ev, "public note").await;
    assert_eq!(m.id.conversation, general);

    assert!(carol.history(&leads, None, 10).await.is_err());
    let probe = alice.history(&leads, None, 10).await.unwrap().messages[0]
        .id
        .clone();
    assert!(carol.message(&probe).await.is_err());
    assert!(carol.send(&leads, "let me in", None, cm()).await.is_err());
    assert!(carol.mark_read(&leads, &probe.ts).await.is_err());
}

#[tokio::test]
async fn history_between_and_around_page_through_a_conversation() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let general = conv(&alice, "general").await;
    let mut ids = Vec::new();
    for i in 0..10 {
        ids.push(
            alice
                .send(&general, &format!("p{i}"), None, cm())
                .await
                .unwrap()
                .id
                .ts,
        );
    }
    // Newest first, in pages.
    let p1 = alice.history(&general, None, 4).await.unwrap();
    assert_eq!(texts(&p1.messages), ["p9", "p8", "p7", "p6"]);
    assert!(p1.has_more);
    let oldest = p1.messages.last().unwrap().id.ts.clone();
    let p2 = alice.history(&general, Some(oldest), 4).await.unwrap();
    assert_eq!(texts(&p2.messages), ["p5", "p4", "p3", "p2"]);

    // Strictly between two timestamps.
    let between = alice
        .history_between(&general, ids[2].clone(), Some(ids[7].clone()), 50)
        .await
        .unwrap();
    assert_eq!(texts(&between.messages), ["p6", "p5", "p4", "p3"]);
    assert!(!between.has_more);
    let capped = alice
        .history_between(&general, ids[2].clone(), Some(ids[7].clone()), 2)
        .await
        .unwrap();
    assert_eq!(texts(&capped.messages), ["p6", "p5"]);
    assert!(capped.has_more);

    // Around: ascending, the target included, with both directions open.
    let around = alice.history_around(&general, &ids[5], 5).await.unwrap();
    assert_eq!(around.messages.len(), 5);
    assert!(around.messages.windows(2).all(|w| w[0].id.ts < w[1].id.ts));
    assert!(around.messages.iter().any(|m| m.id.ts == ids[5]));
    assert!(around.has_more_before && around.has_more_after);
}

#[tokio::test]
async fn open_direct_returns_the_conversation_with_the_peer() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, carol) = (srv.provider("alice").await, srv.provider("carol").await);
    let carol_id = user(&alice, "carol").await;
    let dm = alice.open_direct(&carol_id).await.unwrap();
    assert_eq!(dm.kind, ConversationKind::Direct);
    assert_eq!(dm.peer, Some(carol_id));
    let again = alice
        .open_direct(&user(&alice, "carol").await)
        .await
        .unwrap();
    assert_eq!(dm.id, again.id);
    alice.send(&dm.id, "psst", None, cm()).await.unwrap();
    let h = carol.history(&dm.id, None, 10).await.unwrap();
    assert_eq!(texts(&h.messages), ["psst"]);
}

#[tokio::test]
async fn structured_text_round_trips_through_encoder_server_and_parser() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let factory = NativeFactory::new(
        tokio::runtime::Handle::current(),
        vec![srv.account("alice")],
    );
    let (encoder, parser, codec) = (
        factory.encoder(),
        factory.content_parser(),
        factory.ext_codec(),
    );
    let general = conv(&alice, "general").await;
    let bob_id = user(&alice, "bob").await;
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;

    let composed = ComposedText::new(
        "hi @bob\nsecond line",
        vec![ComposedSpan {
            range: 3..7,
            inline: Inline::User {
                id: bob_id.clone(),
                label: None,
            },
        }],
    );
    let wire = encoder.encode(&composed);
    alice.send(&general, &wire, None, cm()).await.unwrap();
    let got = match next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::MessagePosted(m) if m.text.starts_with("hi")),
    )
    .await
    {
        ProviderEvent::MessagePosted(m) => m,
        _ => unreachable!(),
    };
    assert!(
        got.text.contains("second line"),
        "server's plain text: {}",
        got.text
    );
    assert_eq!(
        got.mentions.as_ref(),
        [domain::Mention::User(bob_id.clone())]
    );
    let rich = parser.parse(&got);
    let Block::Paragraph(inlines) = &rich.blocks[0] else {
        panic!("{rich:?}")
    };
    assert!(
        inlines
            .iter()
            .any(|i| matches!(i, Inline::User { id, .. } if *id == bob_id))
    );
    assert!(inlines.iter().any(|i| matches!(i, Inline::LineBreak)));
    // The extension survives the cache codec.
    let bytes = codec
        .encode(ExtKind::Message, &got.ext)
        .expect("content persisted");
    let back = codec.decode(ExtKind::Message, &bytes);
    let mut again = got.clone();
    again.ext = back;
    assert_eq!(parser.parse(&again), rich);
}

#[tokio::test]
async fn typing_reaches_the_other_user() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let factory = NativeFactory::new(
        tokio::runtime::Handle::current(),
        vec![srv.account("alice")],
    );
    let alice = factory
        .start_native(&srv.account("alice").key)
        .await
        .unwrap();
    let bob = srv.provider("bob").await;
    let general = conv(&bob, "general").await;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    alice.send_typing(&general, None).await.unwrap();
    match next(&mut bob_ev, |e| matches!(e, ProviderEvent::Typing { .. })).await {
        ProviderEvent::Typing {
            conversation,
            user,
            thread,
        } => {
            assert_eq!(conversation, general);
            assert_eq!(user, alice.bootstrap().await.unwrap().self_user);
            assert!(thread.is_none());
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn server_restart_reconnects_and_resumes() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let mut ev = bob.events();
    assert!(matches!(
        connected(&mut ev).await,
        ProviderEvent::Connected { reconnect: false }
    ));
    alice
        .send(&general, "before restart", None, cm())
        .await
        .unwrap();
    posted(&mut ev, "before restart").await;

    srv.restart().await;

    next(&mut ev, |e| matches!(e, ProviderEvent::Disconnected)).await;
    assert!(matches!(
        connected(&mut ev).await,
        ProviderEvent::Connected { reconnect: true }
    ));
    // The old providers keep working against the restarted server.
    alice
        .send(&general, "after restart", None, cm())
        .await
        .unwrap();
    assert_eq!(
        &*posted(&mut ev, "after restart").await.text,
        "after restart"
    );
    let h = bob.history(&general, None, 50).await.unwrap();
    let t = texts(&h.messages);
    assert!(t.contains(&"before restart".to_owned()) && t.contains(&"after restart".to_owned()));
    assert!(
        none_within(
            &mut ev,
            |e| matches!(e, ProviderEvent::MessagePosted(m) if &*m.text == "before restart")
        )
        .await
    );
}

fn emoji(name: &str) -> domain::EmojiRef {
    domain::EmojiRef {
        shortcode: name.into(),
        unicode: None,
        skin_tone: None,
    }
}

#[tokio::test]
async fn react_adds_and_removes_and_the_other_user_hears_both() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    let m = alice
        .send(&general, "react to me", None, cm())
        .await
        .unwrap();
    alice.react(&m.id, &emoji("tada"), true).await.unwrap();
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::ReactionChanged { .. })
    })
    .await
    {
        ProviderEvent::ReactionChanged {
            id, emoji, added, ..
        } => {
            assert_eq!((id, &*emoji.shortcode, added), (m.id.clone(), "tada", true));
        }
        _ => unreachable!(),
    }
    // Adding twice is harmless; removing tells the other user.
    alice.react(&m.id, &emoji("tada"), true).await.unwrap();
    alice.react(&m.id, &emoji("tada"), false).await.unwrap();
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::ReactionChanged { added: false, .. })
    })
    .await
    {
        ProviderEvent::ReactionChanged { added, .. } => assert!(!added),
        _ => unreachable!(),
    }
    // A Unicode reaction travels as the sequence.
    let thumbs = domain::EmojiRef {
        shortcode: "+1".into(),
        unicode: Some("\u{1F44D}".into()),
        skin_tone: None,
    };
    alice.react(&m.id, &thumbs, true).await.unwrap();
    let got = bob.message(&m.id).await.unwrap();
    assert_eq!(got.reactions.len(), 1);
}

#[tokio::test]
async fn counts_come_from_the_counts_call_and_thread_read_moves_the_marker() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    let root = alice
        .send(&general, "thread root", None, cm())
        .await
        .unwrap();
    let reply = bob
        .reply(&general, &root.id.ts, "a reply", false, cm())
        .await
        .unwrap();
    let before = bob.counts().await.unwrap();
    let c = before.iter().find(|c| c.conversation == general).unwrap();
    assert!(c.latest.is_some());
    assert!(c.unread, "alice's root is unread for bob");
    bob.mark_read(&general, &root.id.ts).await.unwrap();
    let after = bob.counts().await.unwrap();
    let c = after.iter().find(|c| c.conversation == general).unwrap();
    assert_eq!(c.last_read.as_ref(), Some(&root.id.ts));
    // The thread marker moves for the replier's other device.
    let mut bob2 = srv.provider("bob").await.events();
    connected(&mut bob2).await;
    alice
        .mark_thread_read(&general, &root.id.ts, &reply.id.ts)
        .await
        .unwrap();
    bob.mark_thread_read(&general, &root.id.ts, &reply.id.ts)
        .await
        .unwrap();
    match next(&mut bob2, |e| {
        matches!(e, ProviderEvent::ThreadReadMarker { .. })
    })
    .await
    {
        ProviderEvent::ThreadReadMarker { root: r, ts } => {
            assert_eq!((r, ts), (root.id.clone(), reply.id.ts.clone()));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn upload_sends_a_file_in_three_steps_and_download_and_fetch_read_it_back() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("notes.txt");
    std::fs::write(&src, b"hello from the provider").unwrap();
    let m = alice
        .upload(
            &general,
            None,
            vec![domain::Upload {
                source: domain::UploadSource::Path(src.clone()),
                name: "notes.txt".into(),
                mime: "text/plain".into(),
                size: 23,
                filetype: None,
                clip: None,
            }],
            Some("see the file"),
            cm(),
        )
        .await
        .unwrap();
    assert_eq!(m.files.len(), 1);
    assert_eq!(&*m.files[0].name, "notes.txt");
    // The other user sees it in history and reads the bytes.
    let h = bob.history(&general, None, 10).await.unwrap();
    let theirs = h.messages.iter().find(|x| x.id == m.id).unwrap();
    let url = theirs.files[0]
        .download
        .clone()
        .expect("a download address");
    let bytes = bob.fetch(&url, 1024).await.unwrap();
    assert_eq!(bytes, b"hello from the provider");
    assert!(bob.fetch(&url, 5).await.is_err(), "the size limit holds");
    let dest = dir.path().join("copy.txt");
    let n = bob.download(&url, &dest).await.unwrap();
    assert_eq!(n, 23);
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello from the provider");
    // The token never goes to another host.
    let other = domain::RemoteUrl("http://127.0.0.1:1/v1/x".into());
    assert!(matches!(
        bob.fetch(&other, 10).await,
        Err(ProviderError::NotAllowed(_))
    ));
}

#[tokio::test]
async fn search_finds_messages_files_and_conversations() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let general = conv(&alice, "general").await;
    alice
        .send(&general, "the quarterly zeppelin report", None, cm())
        .await
        .unwrap();
    let q = domain::SearchQuery {
        text: "zeppelin".into(),
        ..Default::default()
    };
    let page = alice.search_messages(&q, None, 10).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].snippet.contains("zeppelin"));
    assert!(!page.items[0].snippet.contains('\u{2}'));
    let none = domain::SearchQuery {
        text: "nonexistentword".into(),
        ..Default::default()
    };
    assert!(
        alice
            .search_messages(&none, None, 10)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("budget.txt");
    std::fs::write(&f, b"numbers").unwrap();
    alice
        .upload(
            &general,
            None,
            vec![domain::Upload {
                source: domain::UploadSource::Path(f),
                name: "budget.txt".into(),
                mime: "text/plain".into(),
                size: 7,
                filetype: None,
                clip: None,
            }],
            None,
            cm(),
        )
        .await
        .unwrap();
    let files = alice
        .search_files(
            &domain::SearchQuery {
                text: "budget".into(),
                ..Default::default()
            },
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(files.items.len(), 1);
    assert_eq!(files.items[0].conversation.as_ref(), Some(&general));
    let convs = alice.search_conversations("gener", 10).await.unwrap();
    assert!(convs.iter().any(|c| c.id == general));
}

#[tokio::test]
async fn members_lookup_pins_and_status_work_through_the_provider() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    let bob_id = user(&alice, "bob").await;
    let found = alice.members(std::slice::from_ref(&bob_id)).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(&*found[0].handle, "bob");
    // Pin and unpin.
    let m = alice.send(&general, "pin me", None, cm()).await.unwrap();
    alice.set_pinned(&m.id, true).await.unwrap();
    let pins = bob.pins(&general).await.unwrap();
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].message, m.id);
    alice.set_pinned(&m.id, false).await.unwrap();
    assert!(bob.pins(&general).await.unwrap().is_empty());
    // Status shows in the directory for the other user.
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    alice
        .set_status(Some(domain::Status {
            emoji: Some(emoji("palm_tree")),
            text: "on holiday".into(),
            expires: None,
        }))
        .await
        .unwrap();
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::MemberUpdated(m) if &*m.handle == "alice" && m.status.is_some())
    })
    .await
    {
        ProviderEvent::MemberUpdated(m) => {
            assert_eq!(&*m.status.unwrap().text, "on holiday");
        }
        _ => unreachable!(),
    }
    alice.set_status(None).await.unwrap();
    next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::MemberUpdated(m) if &*m.handle == "alice" && m.status.is_none())
    })
    .await;
}

#[tokio::test]
async fn watching_presence_subscribes_over_the_socket_and_again_after_a_reconnect() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let bob_id = user(&alice, "bob").await;
    let mut ev = alice.events();
    connected(&mut ev).await;
    alice
        .watch_presence(std::slice::from_ref(&bob_id))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let bob = srv.provider("bob").await;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    match next(&mut ev, |e| {
        matches!(e, ProviderEvent::Presence { active: true, .. })
    })
    .await
    {
        ProviderEvent::Presence { user, active } => {
            assert_eq!((user, active), (bob_id.clone(), true))
        }
        _ => unreachable!(),
    }
    // The list survives a server restart: bob reconnects, alice hears again.
    srv.restart().await;
    next(&mut ev, |e| {
        matches!(e, ProviderEvent::Connected { reconnect: true })
    })
    .await;
    next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::Connected { reconnect: true })
    })
    .await;
    next(&mut ev, |e| {
        matches!(e, ProviderEvent::Presence { active: true, .. })
    })
    .await;
}

// ---------------------------------------------------- lists the user keeps

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn schedule_lists_and_deletes_a_scheduled_message() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().scheduled_send);
    let general = conv(&alice, "general").await;
    let mut ev = alice.events();
    connected(&mut ev).await;
    let at = now_secs() + 3600;
    let s = alice
        .schedule(&general, None, "send me later", at)
        .await
        .unwrap();
    assert_eq!(s.conversation, general);
    assert_eq!(&*s.text, "send me later");
    assert_eq!(s.post_at, at);
    assert!(s.thread.is_none());
    next(&mut ev, |e| matches!(e, ProviderEvent::ScheduledChanged)).await;
    let list = alice.scheduled().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, s.id);
    assert!(bob.scheduled().await.unwrap().is_empty());
    alice.delete_scheduled(&s).await.unwrap();
    assert!(alice.scheduled().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_scheduled_reply_keeps_its_thread() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let general = conv(&alice, "general").await;
    let root = alice
        .send(&general, "root of it", None, cm())
        .await
        .unwrap();
    let s = alice
        .schedule(
            &general,
            Some(root.id.ts.clone()),
            "later reply",
            now_secs() + 600,
        )
        .await
        .unwrap();
    assert_eq!(
        s.thread.as_ref().map(|t| t.0.clone()),
        Some(root.id.ts.0.clone())
    );
}

#[tokio::test]
async fn reminders_are_added_listed_completed_and_deleted() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().reminders);
    let mut ev = alice.events();
    connected(&mut ev).await;
    let me = alice.bootstrap().await.unwrap().self_user;
    let r = alice
        .add_reminder("buy milk", "in 1 hour", None, None)
        .await
        .unwrap();
    assert_eq!(&*r.text, "buy milk");
    assert_eq!(r.for_user, me);
    assert!(!r.completed && !r.recurring);
    let due = r.due.expect("a due time");
    assert!((due - (now_secs() + 3600)).abs() < 30, "{due}");
    next(&mut ev, |e| matches!(e, ProviderEvent::RemindersChanged)).await;
    let list = alice.reminders().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, r.id);
    assert!(bob.reminders().await.unwrap().is_empty());
    // A phrase nobody can read is refused, not guessed.
    assert!(
        alice
            .add_reminder("x", "whenever", None, None)
            .await
            .is_err()
    );
    alice.complete_reminder(&r.id).await.unwrap();
    assert!(alice.reminders().await.unwrap()[0].completed);
    alice.delete_reminder(&r.id).await.unwrap();
    assert!(alice.reminders().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_daily_reminder_recurs() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let r = alice
        .add_reminder("stretch", "every day", None, None)
        .await
        .unwrap();
    assert!(r.recurring);
    assert_eq!(r.interval_secs, 86_400);
}

#[tokio::test]
async fn saved_items_are_set_listed_and_cleared() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(
        alice.capabilities().saved
            && alice.capabilities().saved_manage
            && alice.capabilities().saved_archive
    );
    let general = conv(&alice, "general").await;
    let m = alice.send(&general, "keep this", None, cm()).await.unwrap();
    let mut ev = alice.events();
    connected(&mut ev).await;
    alice.set_saved(&m.id, true).await.unwrap();
    next(&mut ev, |e| matches!(e, ProviderEvent::SavedChanged)).await;
    let page = alice.saved(SavedFilter::InProgress, None).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].message, m.id);
    assert!(!page.items[0].done);
    assert!(page.items[0].saved_at > 0);
    assert!(alice.message(&m.id).await.unwrap().saved);
    assert!(
        bob.saved(SavedFilter::InProgress, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    // Due date, done, archived and back, each read under its own tab.
    alice
        .update_saved(
            &m.id,
            SavedChange {
                due: Some(Some(2_000_000_000)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let page = alice.saved(SavedFilter::InProgress, None).await.unwrap();
    assert_eq!(page.items[0].due, Some(2_000_000_000));
    alice
        .update_saved(
            &m.id,
            SavedChange {
                done: Some(true),
                due: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        alice
            .saved(SavedFilter::InProgress, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let done = alice.saved(SavedFilter::Completed, None).await.unwrap();
    assert!(done.items[0].done && done.items[0].due.is_none());
    // Active lists open and done items together.
    assert_eq!(
        alice
            .saved(SavedFilter::Active, None)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    alice
        .update_saved(
            &m.id,
            SavedChange {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        alice
            .saved(SavedFilter::Completed, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        alice
            .saved(SavedFilter::Archived, None)
            .await
            .unwrap()
            .items[0]
            .archived
    );
    // The archived item is not Active: the unfiltered listing is cut client side.
    assert!(
        alice
            .saved(SavedFilter::Active, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    alice
        .update_saved(
            &m.id,
            SavedChange {
                archived: Some(false),
                done: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        alice
            .saved(SavedFilter::InProgress, None)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    alice.set_saved(&m.id, false).await.unwrap();
    assert!(
        alice
            .saved(SavedFilter::InProgress, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    // Clearing what is not saved is harmless.
    alice.set_saved(&m.id, false).await.unwrap();
}

#[tokio::test]
async fn bookmarks_are_added_listed_and_removed() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().bookmarks);
    let general = conv(&alice, "general").await;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    let b = alice
        .add_bookmark(&general, "Handbook", "https://example.org/handbook")
        .await
        .unwrap();
    assert_eq!(&*b.title, "Handbook");
    assert_eq!(&*b.link, "https://example.org/handbook");
    assert_eq!(b.conversation, general);
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::BookmarksChanged(_))
    })
    .await
    {
        ProviderEvent::BookmarksChanged(c) => assert_eq!(c, general),
        _ => unreachable!(),
    }
    let list = bob.bookmarks(&general).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, b.id);
    let e = alice
        .edit_bookmark(&general, &b.id, "Wiki", "https://example.org/wiki")
        .await
        .unwrap();
    assert_eq!(e.id, b.id);
    assert_eq!(&*e.title, "Wiki");
    assert_eq!(&*e.link, "https://example.org/wiki");
    alice.remove_bookmark(&general, &b.id).await.unwrap();
    assert!(alice.bookmarks(&general).await.unwrap().is_empty());
}

#[tokio::test]
async fn snooze_sets_and_ends_do_not_disturb() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().dnd);
    let me = alice.bootstrap().await.unwrap().self_user;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    let before = alice.dnd().await.unwrap();
    assert!(!before.enabled && before.snooze_until.is_none());
    let s = alice.snooze(30).await.unwrap();
    assert!(s.enabled);
    let until = s.snooze_until.expect("snooze end");
    assert!((until - (now_secs() + 1800)).abs() < 30, "{until}");
    assert!(s.active(now_secs()));
    assert_eq!(alice.dnd().await.unwrap().snooze_until, Some(until));
    match next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::DndChanged { user, .. } if *user == me),
    )
    .await
    {
        ProviderEvent::DndChanged { status, .. } => assert!(status.enabled),
        _ => unreachable!(),
    }
    let theirs = bob.dnd_users(std::slice::from_ref(&me)).await.unwrap();
    assert_eq!(theirs.get(&me).map(|d| d.enabled), Some(true));
    let off = alice.end_snooze().await.unwrap();
    assert!(!off.enabled && off.snooze_until.is_none());
    assert!(!alice.dnd().await.unwrap().active(now_secs()));
}

#[tokio::test]
async fn notify_prefs_are_read_set_and_pushed() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    assert!(alice.capabilities().notify_prefs);
    let general = conv(&alice, "general").await;
    let mut ev = alice.events();
    connected(&mut ev).await;
    let all = alice.notify_prefs().await.unwrap();
    assert_eq!(
        all.get(&general),
        Some(&domain::ConversationPrefs::default())
    );
    let want = domain::ConversationPrefs {
        level: domain::NotifyLevel::Mentions,
        muted: true,
    };
    alice.set_notify_prefs(&general, want).await.unwrap();
    match next(&mut ev, |e| {
        matches!(e, ProviderEvent::NotifyPrefsChanged(_))
    })
    .await
    {
        ProviderEvent::NotifyPrefsChanged(m) => assert_eq!(m.get(&general), Some(&want)),
        _ => unreachable!(),
    }
    assert_eq!(
        alice.notify_prefs().await.unwrap().get(&general),
        Some(&want)
    );
    let b = alice.bootstrap().await.unwrap();
    assert!(
        b.conversations
            .iter()
            .find(|c| c.id == general)
            .unwrap()
            .is_muted
    );
}

#[tokio::test]
async fn thread_inbox_lists_followed_threads_with_unread_replies() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().thread_inbox);
    let general = conv(&alice, "general").await;
    let root = alice
        .send(&general, "thread start", None, cm())
        .await
        .unwrap();
    let mut ev = alice.events();
    connected(&mut ev).await;
    bob.reply(&general, &root.id.ts, "first answer", false, cm())
        .await
        .unwrap();
    next(&mut ev, |e| matches!(e, ProviderEvent::ThreadInboxChanged)).await;
    let page = alice.thread_inbox(None).await.unwrap();
    let t = page
        .items
        .iter()
        .find(|t| t.root == root.id)
        .expect("the thread");
    assert_eq!(t.unread_replies, 1);
    assert!(t.latest.0.as_ref() >= root.id.ts.0.as_ref());
}

#[tokio::test]
async fn profile_shows_a_person_and_their_status() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let me = alice.bootstrap().await.unwrap().self_user;
    let bobid = user(&alice, "bob").await;
    let p = alice.profile(&bobid).await.unwrap();
    assert_eq!(p.user, bobid);
    assert!(!p.display_name.is_empty());
    assert!(!p.is_bot && !p.deleted);
    assert!(p.status.is_none());
    bob.set_status(Some(domain::Status {
        emoji: None,
        text: "heads down".into(),
        expires: None,
    }))
    .await
    .unwrap();
    let p = alice.profile(&bobid).await.unwrap();
    assert_eq!(p.status.as_ref().map(|s| &*s.text), Some("heads down"));
    assert_ne!(me, bobid);
}

#[tokio::test]
async fn set_presence_away_is_pushed_to_watchers() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let aid = alice.bootstrap().await.unwrap().self_user;
    let mut alice_ev = alice.events();
    connected(&mut alice_ev).await;
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    bob.watch_presence(std::slice::from_ref(&aid))
        .await
        .unwrap();
    let is = |active: bool, aid: UserId| move |e: &ProviderEvent| matches!(e, ProviderEvent::Presence { user, active: a } if *user == aid && *a == active);
    next(&mut bob_ev, is(true, aid.clone())).await;
    alice
        .set_presence(domain::PresenceSetting::Away)
        .await
        .unwrap();
    next(&mut bob_ev, is(false, aid.clone())).await;
    alice
        .set_presence(domain::PresenceSetting::Auto)
        .await
        .unwrap();
    next(&mut bob_ev, is(true, aid)).await;
}

/// A 1x1 PNG, used as a custom emoji image.
fn png() -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lK3Q6wAAAABJRU5ErkJggg==")
        .unwrap()
}

/// The server's JSON API as one user, for what the provider trait has no slot
/// for (uploads, organisaton settings, devices).
struct Api {
    base: String,
    token: String,
    ws: String,
}

impl Api {
    async fn new(srv: &Srv, who: &str) -> Api {
        let base = format!("http://{}", srv.addr);
        let token = format!("tok-{who}");
        let session: serde_json::Value = reqwest::Client::new()
            .get(format!("{base}/v1/session"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let ws = session["workspaces"][0]["id"].as_str().unwrap().to_owned();
        Api { base, token, ws }
    }

    fn wpath(&self, rest: &str) -> String {
        format!("{}/v1/workspaces/{}{rest}", self.base, self.ws)
    }

    async fn send(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<serde_json::Value>,
    ) -> reqwest::Response {
        let mut r = reqwest::Client::new()
            .request(method, url)
            .bearer_auth(&self.token);
        if let Some(b) = body {
            r = r.json(&b);
        }
        r.send().await.unwrap()
    }

    /// The three upload steps; returns the file id.
    async fn upload(&self, name: &str, mime: &str, bytes: Vec<u8>) -> String {
        let ticket: serde_json::Value = self
            .send(
                reqwest::Method::POST,
                &self.wpath("/files"),
                Some(serde_json::json!({
                    "name": name,
                    "mime": mime,
                    "size": bytes.len(),
                })),
            )
            .await
            .json()
            .await
            .unwrap();
        let id = ticket["file"]["id"].as_str().unwrap().to_owned();
        let url = ticket["upload"]["url"].as_str().unwrap().to_owned();
        let mut put = reqwest::Client::new().put(url).body(bytes);
        if let Some(headers) = ticket["upload"]["headers"].as_object() {
            for (k, v) in headers {
                put = put.header(k, v.as_str().unwrap());
            }
        }
        assert!(put.send().await.unwrap().status().is_success());
        let done = self
            .send(
                reqwest::Method::POST,
                &self.wpath(&format!("/files/{id}/complete")),
                Some(serde_json::json!({})),
            )
            .await;
        assert_eq!(done.status().as_u16(), 200);
        id
    }

    async fn emoji_new(&self, body: serde_json::Value) -> reqwest::Response {
        self.send(reqwest::Method::POST, &self.wpath("/emoji"), Some(body))
            .await
    }
}

#[tokio::test]
async fn custom_emoji_lists_the_workspace_emoji() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    assert!(alice.capabilities().custom_emoji);
    assert!(alice.custom_emoji().await.unwrap().is_empty());
    let mut ev = alice.events();
    connected(&mut ev).await;
    let a = Api::new(&srv, "alice").await;
    let f = a.upload("parrot.png", "image/png", png()).await;
    a.emoji_new(serde_json::json!({"name": "parrot", "file": f}))
        .await
        .error_for_status()
        .unwrap();
    next(&mut ev, |e| matches!(e, ProviderEvent::CustomEmojiChanged)).await;
    let list = alice.custom_emoji().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(&*list[0].shortcode, "parrot");
    match &list[0].image {
        domain::ImageRef::Provider(u) => {
            assert!(u.0.ends_with(&format!("/files/{f}/content")), "{}", u.0)
        }
        other => panic!("{other:?}"),
    }
    // Alice can fetch the image through the provider.
    if let domain::ImageRef::Provider(u) = &list[0].image {
        assert_eq!(alice.fetch(u, 1 << 20).await.unwrap(), png());
    }
}

#[tokio::test]
async fn web_url_is_the_permalink_of_a_message_seen_by_the_provider() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    let m = alice.send(&general, "link me", None, cm()).await.unwrap();
    let url = alice.web_url(&m.id).expect("a permalink");
    assert!(url.starts_with(&format!("http://{}/m/", srv.addr)), "{url}");
    // A message only read from history has one too.
    let h = bob.history(&general, None, 20).await.unwrap();
    let seen = h.messages.iter().find(|x| x.id == m.id).unwrap();
    assert_eq!(bob.web_url(&seen.id).as_deref(), Some(url.as_str()));
    // The link redirects to the app scheme without revealing the message.
    let r = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(&url)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    assert!(
        r.headers()["location"]
            .to_str()
            .unwrap()
            .starts_with("parla://m/")
    );
    // A message the provider never saw has none.
    let unseen = MessageId {
        conversation: general,
        ts: MessageTs("1.000001".into()),
    };
    assert!(alice.web_url(&unseen).is_none());
}

/// A request to the server as `who` without the provider, for what the trait
/// has no slot for (admin settings, mark-all-read).
async fn raw(
    srv: &Srv,
    who: &str,
    method: reqwest::Method,
    rest: &str,
    body: Option<serde_json::Value>,
) -> reqwest::Response {
    let http = reqwest::Client::new();
    let token = format!("tok-{who}");
    let session: serde_json::Value = http
        .get(format!("http://{}/v1/session", srv.addr))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let w = session["workspaces"][0]["id"].as_str().unwrap().to_owned();
    let mut r = http
        .request(
            method,
            format!("http://{}/v1/workspaces/{w}{rest}", srv.addr),
        )
        .bearer_auth(&token);
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

#[tokio::test]
async fn a_channel_call_is_started_joined_listed_and_left() {
    let Some(srv) = Srv::start_media().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    assert!(alice.capabilities().live_calls && alice.capabilities().call_surface);
    let general = conv(&alice, "general").await;
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;

    let surface = alice.call_surface(&general).await.unwrap();
    assert!(
        surface.url.starts_with("wss://media.example.org"),
        "{}",
        surface.url
    );
    assert!(
        surface.url.contains("#token="),
        "the token travels in the fragment"
    );
    assert!(!surface.url.contains("?token"));
    assert!(
        surface
            .allowed_host_suffixes
            .iter()
            .any(|h| &**h == "media.example.org")
    );

    let started = match next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::LiveCallUpdated(h) if h.conversation == general),
    )
    .await
    {
        ProviderEvent::LiveCallUpdated(h) => h,
        _ => unreachable!(),
    };
    assert_eq!(started.participants.len(), 1);
    assert!(!started.is_dm);
    let listed = bob.live_calls().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, started.id);

    // Bob joins the running call: alice hears of two participants.
    let mut alice_ev = alice.events();
    connected(&mut alice_ev).await;
    bob.call_surface(&general).await.unwrap();
    match next(
        &mut alice_ev,
        |e| matches!(e, ProviderEvent::LiveCallUpdated(h) if h.participants.len() == 2),
    )
    .await
    {
        ProviderEvent::LiveCallUpdated(h) => assert_eq!(h.id, started.id),
        _ => unreachable!(),
    }
    bob.leave_live_call(&general).await.unwrap();
    alice.leave_live_call(&general).await.unwrap();
    match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::LiveCallEnded { .. })
    })
    .await
    {
        ProviderEvent::LiveCallEnded {
            conversation,
            id,
            ended,
        } => {
            assert_eq!((conversation, id), (general, started.id));
            assert!(ended > 0);
        }
        _ => unreachable!(),
    }
    assert!(bob.live_calls().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_direct_call_rings_and_declining_stops_the_ring() {
    let Some(srv) = Srv::start_media().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let bob_id = user(&alice, "bob").await;
    let dm = alice.open_direct(&bob_id).await.unwrap();
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    alice.call_surface(&dm.id).await.unwrap();
    let ring = match next(&mut bob_ev, |e| {
        matches!(e, ProviderEvent::LiveCallRing { .. })
    })
    .await
    {
        ProviderEvent::LiveCallRing {
            conversation,
            live_call,
            from,
        } => {
            assert_eq!(conversation, dm.id);
            assert_eq!(from, user(&alice, "alice").await);
            live_call
        }
        _ => unreachable!(),
    };
    bob.decline_live_call(&dm.id, &ring).await.unwrap();
    next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::LiveCallRingCancelled { conversation } if *conversation == dm.id),
    )
    .await;
}

#[tokio::test]
async fn people_search_and_the_web_origin_come_from_the_server() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let found = alice.search_people("bo", 10).await.unwrap();
    assert!(found.iter().any(|m| &*m.handle == "bob"), "{found:?}");
    assert!(found.iter().all(|m| &*m.handle != "carol"));
    let origin = alice.web_origin().expect("discovery names a web origin");
    assert!(origin.contains(&srv.addr.to_string()), "{origin}");
}

#[tokio::test]
async fn policies_narrow_the_capabilities_offered() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let before = srv.provider("bob").await;
    assert!(
        before.capabilities().edit && before.capabilities().delete && before.capabilities().pins
    );
    let r = raw(
        &srv,
        "alice",
        reqwest::Method::PATCH,
        "/settings",
        Some(serde_json::json!({"edit_own": false, "delete_own": false, "permissions": {"pin": "admins"}})),
    )
    .await;
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    let after = srv.provider("bob").await;
    let caps = after.capabilities();
    assert!(!caps.edit && !caps.delete && !caps.pins, "{caps:?}");
    // Reading is untouched, and an admin keeps pinning.
    assert!(caps.threads);
    assert!(srv.provider("alice").await.capabilities().pins);
}

#[tokio::test]
async fn mark_all_read_arrives_as_read_markers() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let (alice, bob) = (srv.provider("alice").await, srv.provider("bob").await);
    let general = conv(&alice, "general").await;
    alice
        .send(&general, "unread for bob", None, cm())
        .await
        .unwrap();
    bob.bootstrap().await.unwrap();
    let mut bob_ev = bob.events();
    connected(&mut bob_ev).await;
    let r = raw(
        &srv,
        "bob",
        reqwest::Method::POST,
        "/read-all",
        Some(serde_json::json!({})),
    )
    .await;
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    next(
        &mut bob_ev,
        |e| matches!(e, ProviderEvent::ReadMarker { conversation, .. } if *conversation == general),
    )
    .await;
    let counts = bob.counts().await.unwrap();
    assert!(counts.iter().all(|c| !c.unread));
}

// ---- sign-in, renewal and the end of a session

// ---- sign-in, renewal and the end of a session

const PW: &str = "correct horse battery";

fn address(srv: &Srv) -> String {
    srv.addr.to_string()
}

// RFC 6238 (SHA-1, 30 seconds, six digits), with the base32 decoding the
// server's enrolment uses. The server's own helpers are not reachable here.

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_decode(s: &str) -> Vec<u8> {
    let (mut buf, mut bits) = (0u32, 0u32);
    let mut out = vec![];
    for c in s.chars().filter(|c| *c != '=' && !c.is_whitespace()) {
        let v = B32
            .iter()
            .position(|&x| x as char == c.to_ascii_uppercase())
            .expect("a base32 digit") as u32;
        buf = buf << 5 | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    out
}

fn totp_code(secret: &[u8], step: u64) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    use sha1::Sha1;
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(secret).expect("any key length");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 15) as usize;
    let n = u32::from_be_bytes([h[off] & 0x7f, h[off + 1], h[off + 2], h[off + 3]]);
    format!("{:06}", n % 1_000_000)
}

fn totp_step(now_s: u64) -> u64 {
    now_s / 30
}

struct Page {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: String,
}

impl Page {
    fn location(&self) -> String {
        self.headers
            .get("location")
            .unwrap_or_else(|| panic!("no Location ({}): {}", self.status, self.body))
            .to_str()
            .unwrap()
            .to_owned()
    }

    fn csrf(&self) -> String {
        let key = "name=\"csrf\" value=\"";
        let i = self
            .body
            .find(key)
            .unwrap_or_else(|| panic!("no csrf field in ({}): {}", self.status, self.body))
            + key.len();
        self.body[i..i + self.body[i..].find('"').unwrap()].to_owned()
    }
}

/// A browser that follows redirects by hand and keeps the sign-in cookie.
struct Browser {
    http: reqwest::Client,
    base: String,
    cookie: Option<String>,
    last_req: Option<String>,
}

impl Browser {
    fn new(srv: &Srv) -> Self {
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            base: format!("http://{}", srv.addr),
            cookie: None,
            last_req: None,
        }
    }

    async fn send(&mut self, rb: reqwest::RequestBuilder) -> Page {
        let rb = match &self.cookie {
            Some(c) => rb.header("cookie", format!("parla_sid={c}")),
            None => rb,
        };
        let r = rb.send().await.expect("request");
        let status = r.status().as_u16();
        let headers = r.headers().clone();
        for v in headers.get_all("set-cookie") {
            let v = v.to_str().unwrap();
            if let Some(rest) = v.strip_prefix("parla_sid=") {
                self.cookie = Some(rest.split(';').next().unwrap().to_owned());
            }
        }
        let body = r.text().await.unwrap_or_default();
        if let Some(i) = body.find("name=\"req\" value=\"") {
            let s = i + "name=\"req\" value=\"".len();
            self.last_req = body[s..].find('"').map(|e| body[s..s + e].to_owned());
        }
        Page {
            status,
            headers,
            body,
        }
    }

    async fn get(&mut self, path: &str) -> Page {
        let rb = self.http.get(format!("{}{path}", self.base));
        self.send(rb).await
    }

    async fn follow(&mut self, location: &str) -> Page {
        let url = if location.starts_with("http") {
            location.to_owned()
        } else {
            format!("{}{location}", self.base)
        };
        let rb = self.http.get(url);
        self.send(rb).await
    }

    async fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Page {
        let mut fields = fields.to_vec();
        let req = self.last_req.clone().unwrap_or_default();
        if path.ends_with("/oauth/continue") && !fields.iter().any(|(k, _)| *k == "req") {
            fields.push(("req", req.as_str()));
        }
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &fields {
            form.append_pair(k, v);
        }
        let rb = self
            .http
            .post(format!("{}{path}", self.base))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form.finish());
        self.send(rb).await
    }
}

/// What the browser does after the person opened the authorisation URL:
/// signs in on the server's pages (with a second factor when asked) and
/// returns the loopback request the browser is sent to.
async fn browse(srv: &Srv, b: &native::auth::Begin, login: &str, second: Option<&str>) -> String {
    let base = format!("http://{}", srv.addr);
    let mut br = Browser::new(srv);
    let p = br.get(b.url.strip_prefix(&base).unwrap()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = br
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", login), ("password", PW)],
        )
        .await;
    let p = match second {
        Some(code) => {
            assert!(
                p.body.contains("name=\"code\""),
                "a second step: {}",
                p.body
            );
            br.post("/signin/code", &[("csrf", &p.csrf()), ("code", code)])
                .await
        }
        None => p,
    };
    assert_eq!(p.status, 303, "{}", p.body);
    let p = br.follow(&p.location()).await;
    let p = br
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    p.location()
}

/// A full sign-in through the provider's own flow.
async fn sign_in(srv: &Srv, login: &str, second: Option<&str>) -> native::auth::Tokens {
    let b = native::auth::start_sign_in(&address(srv), free_port())
        .await
        .unwrap();
    let callback = browse(srv, &b, login, second).await;
    match native::auth::parse_callback(&b, &callback).unwrap() {
        native::auth::Callback::Code(c) => {
            native::auth::complete(&b, &c, "Test laptop").await.unwrap()
        }
        other => panic!("{other:?}"),
    }
}

fn signed_account(
    srv: &Srv,
    t: &native::auth::Tokens,
    seen: Option<Arc<Mutex<Vec<native::auth::Tokens>>>>,
) -> NativeAccount {
    let mut a = NativeAccount::with_token(
        WorkspaceKey::new("native", "demo"),
        address(srv),
        t.access.clone(),
    );
    a.refresh_token = t.refresh.clone();
    if let Some(seen) = seen {
        a.on_tokens = Some(Arc::new(move |t| {
            seen.lock().unwrap().push(t.clone());
            Ok(())
        }));
    }
    a
}

async fn start_native(a: NativeAccount) -> Result<Arc<native::NativeProvider>, ProviderError> {
    let key = a.key.clone();
    NativeFactory::new(tokio::runtime::Handle::current(), vec![a])
        .start_native(&key)
        .await
}

/// Turns on the authenticator for `login` (it has a password).
async fn enrol(srv: &Srv, login: &str) -> Vec<u8> {
    let c = Api::new(srv, login).await;
    let totp = format!("{}/v1/me/totp", c.base);
    let r = c
        .send(
            reqwest::Method::POST,
            &totp,
            Some(serde_json::json!({ "password": PW })),
        )
        .await;
    let status = r.status().as_u16();
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(status, 200, "{body}");
    let secret = base32_decode(body["secret"].as_str().unwrap());
    let now = u64::try_from(now_secs()).unwrap();
    let r = c
        .send(
            reqwest::Method::POST,
            &format!("{totp}/confirm"),
            Some(serde_json::json!({
                "code": totp_code(&secret, totp_step(now)),
            })),
        )
        .await;
    assert_eq!(r.status().as_u16(), 200, "{}", r.text().await.unwrap());
    secret
}

#[tokio::test]
async fn an_expired_access_token_is_renewed_for_requests_and_the_socket() {
    let Some(mut srv) = Srv::start_short_tokens().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    let t = sign_in(&srv, "alice", None).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let p = start_native(signed_account(&srv, &t, Some(seen.clone())))
        .await
        .unwrap();
    p.bootstrap().await.unwrap();
    // The second is over: the next request renews the token and goes through.
    tokio::time::sleep(Duration::from_secs(2)).await;
    p.bootstrap().await.unwrap();
    let now = p.tokens();
    assert_ne!(now.access, t.access);
    assert_ne!(now.refresh, t.refresh, "the refresh token rotates");
    assert_eq!(seen.lock().unwrap().last().unwrap().access, now.access);
    // A socket opened with a token that ran out renews it too.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut ev = p.events();
    connected(&mut ev).await;
    assert_ne!(p.tokens().access, now.access);
}

#[tokio::test]
#[ignore = "a spawned server has no controllable clock and the shortest session lifetime is an hour"]
async fn a_session_past_its_lifetime_ends_cleanly_without_looping() {
    // The in-process server suite covers this with its manual clock; from the
    // client side the elapsed time (at least an hour) cannot be shortened.
}

#[tokio::test]
async fn revoking_the_device_ends_the_socket_with_session_expired() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    let t = sign_in(&srv, "alice", None).await;
    let p = start_native(signed_account(&srv, &t, None)).await.unwrap();
    let mut ev = p.events();
    connected(&mut ev).await;
    let id = t.device_id.clone().unwrap();
    let c = Api::new(&srv, "alice").await;
    let r = c
        .send(
            reqwest::Method::DELETE,
            &format!("{}/v1/devices/{id}", c.base),
            None,
        )
        .await;
    assert_eq!(r.status().as_u16(), 204);
    next(&mut ev, |e| matches!(e, ProviderEvent::SessionExpired)).await;
    assert!(
        tokio::time::timeout(WAIT, ev.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_account_with_an_authenticator_signs_in_through_the_second_step() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    let secret = enrol(&srv, "alice").await;
    // The next step is inside the drift window and has not been used to
    // confirm the enrolment, so the sign-in can follow at once.
    let now = u64::try_from(now_secs()).unwrap();
    let code = totp_code(&secret, totp_step(now) + 1);
    let t = sign_in(&srv, "alice", Some(&code)).await;
    let p = start_native(signed_account(&srv, &t, None)).await.unwrap();
    assert_eq!(&*p.bootstrap().await.unwrap().workspace_name, "Demo");
}

#[tokio::test]
async fn a_member_held_at_enrolment_gets_a_clear_error_and_can_end_up_signed_in() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    srv.give_password("bob", PW).await;
    enrol(&srv, "alice").await;
    let c = Api::new(&srv, "alice").await;
    let r = c
        .send(
            reqwest::Method::PATCH,
            &format!("{}/v1/admin/org", c.base),
            Some(serde_json::json!({ "require_two_factor": true })),
        )
        .await;
    assert_eq!(r.status().as_u16(), 200, "{}", r.text().await.unwrap());
    // Bob signs in with his password and is held at the enrolment step.
    let t = sign_in(&srv, "bob", None).await;
    let err = start_native(signed_account(&srv, &t, None))
        .await
        .err()
        .unwrap();
    match err {
        ProviderError::Localized(text) => {
            assert_eq!(&*text.ns, "native");
            assert_eq!(&*text.id, "error-two-factor-required");
        }
        other => panic!("{other:?}"),
    }
    // Finishing the enrolment (in the browser, here through the API) lets him in.
    enrol(&srv, "bob").await;
    start_native(signed_account(&srv, &t, None)).await.unwrap();
}

#[tokio::test]
async fn a_refusal_in_the_browser_is_a_provider_error_and_other_requests_are_ignored() {
    let Some(mut srv) = Srv::start().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    let base = format!("http://{}", srv.addr);
    let b = native::auth::start_sign_in(&address(&srv), free_port())
        .await
        .unwrap();
    // A stray request on the listener does not end the flow.
    assert_eq!(
        native::auth::parse_callback(&b, "/callback?code=x&state=nope&iss=y").unwrap(),
        native::auth::Callback::Ignored
    );
    // Pressing "deny" on the consent page redirects with access_denied.
    let mut br = Browser::new(&srv);
    let p = br.get(b.url.strip_prefix(&base).unwrap()).await;
    let p = br
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", PW),
            ],
        )
        .await;
    let p = br.follow(&p.location()).await;
    let p = br
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "deny")],
        )
        .await;
    let err = native::auth::parse_callback(&b, &p.location()).unwrap_err();
    assert!(matches!(err, ProviderError::NotAllowed(_)), "{err:?}");
}

#[tokio::test]
async fn renewed_tokens_that_cannot_be_saved_keep_the_session_working() {
    let Some(mut srv) = Srv::start_short_tokens().await else {
        return;
    };
    srv.give_password("alice", PW).await;
    let t = sign_in(&srv, "alice", None).await;
    let mut a = signed_account(&srv, &t, None);
    a.on_tokens = Some(Arc::new(|_| Err("the keychain is locked".to_owned())));
    let p = start_native(a).await.unwrap();
    p.bootstrap().await.unwrap();
    assert!(!p.tokens_unsaved());
    tokio::time::sleep(Duration::from_secs(2)).await;
    // The renewal works, the save fails: requests go on with the new token.
    p.bootstrap().await.unwrap();
    assert_ne!(p.tokens().access, t.access);
    assert!(p.tokens_unsaved());
    p.bootstrap().await.unwrap();
}

#[tokio::test]
async fn open_group_and_close_conversation() {
    let Some(srv) = Srv::start().await else {
        return;
    };
    let alice = srv.provider("alice").await;
    let caps = alice.capabilities();
    assert!(caps.group_direct && caps.close_direct);
    let (bob, carol) = (user(&alice, "bob").await, user(&alice, "carol").await);
    let g = alice
        .open_group(&[bob.clone(), carol.clone()])
        .await
        .unwrap();
    assert_eq!(g.kind, ConversationKind::Group);
    let again = alice.open_group(&[carol, bob]).await.unwrap();
    assert_eq!(g.id, again.id);
    alice.close_conversation(&g.id).await.unwrap();
    let b = alice.bootstrap().await.unwrap();
    assert!(
        b.conversations
            .iter()
            .find(|c| c.id == g.id)
            .is_none_or(|c| !c.is_open)
    );
}
