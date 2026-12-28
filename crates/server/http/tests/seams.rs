//! Every extension seam, swapped for a test implementation of its own,
//! observed over HTTP and WebSocket; message hooks on every way a post is made,
//! and the roots the core reserves against extensions.

use test_support as common;

use axum::routing::get;
use axum::{Extension, Json, Router};
use common::auth::*;
use common::auto::*;
use common::convs_people::{SEC, T0, clock, events_of, has, quiet};
use common::http::{Client, Got, TestServer};
use parla_server_ext::{
    AuthDescription, AuthError, Authenticator, BlobBody, BlobError, BlobPut, BlobRead, BlobStore,
    BoxFuture, ConversationHome, DataKey, EventObserver, ExtRequest, HookContext, JobSource,
    KeyError, KeyProvider, MediaError, MediaJoin, MediaServer, MessageChange, MessageHook,
    ObservedEvent, OrgContext, OrgResolver, PolicyContext, PolicyProvider, Principal, Rejection,
    RouterExt, SignIn, TokenValidator,
};
use protocol::{ErrorCode, Message, PostMessage};
use serde_json::json;
use server_http::Server;
use server_http::orgs::DevTokens;
use server_http::realtime::{BusMessage, LocalBus};
use server_http::store::{OpenOptions, SqliteStorage, Storage, seed_demo, sql};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

const WAIT: Duration = Duration::from_secs(5);

/// A prepared SQLite organisation with the demo data and its dev tokens.
fn demo_org(dir: &std::path::Path) -> (Arc<SqliteStorage>, String, Arc<DevTokens>) {
    let s = Arc::new(SqliteStorage::open(dir.join("org.db"), OpenOptions::default()).unwrap());
    let org = seed_demo(&*s).unwrap().org.id;
    let tokens = Arc::new(
        DevTokens::new(
            &[("tok-alice".to_owned(), "alice".to_owned())],
            "chat admin",
            &*s,
        )
        .unwrap(),
    );
    (s, org, tokens)
}

async fn plain(srv: &TestServer) -> Client {
    srv.client("alice").await
}

// ------------------------------------------------------------ OrgResolver

struct Gate {
    ctx: OrgContext<dyn Storage>,
    seen: AtomicUsize,
}

impl OrgResolver<dyn Storage> for Gate {
    fn resolve(&self, host: Option<&str>, _path: &str) -> Option<OrgContext<dyn Storage>> {
        self.seen.fetch_add(1, Ordering::SeqCst);
        if host.is_some_and(|h| h.starts_with("blocked.")) {
            return None;
        }
        Some(self.ctx.clone())
    }
}

#[tokio::test]
async fn the_org_resolver_decides_which_organisation_a_request_belongs_to() {
    let d = tempfile::tempdir().unwrap();
    let (storage, org, tokens) = demo_org(d.path());
    let gate = Arc::new(Gate {
        ctx: OrgContext {
            org_id: org,
            storage: storage as Arc<dyn Storage>,
        },
        seen: AtomicUsize::new(0),
    });
    let srv = TestServer::start_built(
        |_| {},
        |b| b.org_resolver(gate.clone()).token_validator(tokens),
    )
    .await;
    let alice = plain(&srv).await;
    alice.get("/v1/session").await.expect(200);
    assert!(
        gate.seen.load(Ordering::SeqCst) > 1,
        "the resolver was asked"
    );
    let r = reqwest::Client::new()
        .get(format!("{}/.well-known/parla", srv.base))
        .header("host", "blocked.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404, "the resolver said no");
}

// --------------------------------------------------------- TokenValidator

#[derive(Default)]
struct Magic {
    who: OnceLock<Principal>,
}

impl TokenValidator for Magic {
    fn validate<'a>(
        &'a self,
        _org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move {
            match (bearer, self.who.get()) {
                ("abracadabra", Some(p)) => Ok(p.clone()),
                ("expired", _) => Err(AuthError::Expired),
                _ => Err(AuthError::Invalid),
            }
        })
    }
    fn describe(&self) -> AuthDescription {
        AuthDescription {
            methods: vec!["spell".into()],
            dev_tokens: false,
        }
    }
}

#[tokio::test]
async fn the_token_validator_decides_who_a_bearer_token_stands_for() {
    let magic = Arc::new(Magic::default());
    let srv = TestServer::start_built(|_| {}, |b| b.token_validator(magic.clone())).await;
    magic
        .who
        .set(Principal {
            user_id: user_id(&srv, "bob"),
            device_id: "dev_magic".into(),
            scope: "chat".into(),
            expires_us: None,
        })
        .unwrap();
    let base = &srv.base;
    let spell = Client::raw(base, "abracadabra");
    let s = spell.get("/v1/session").await.expect(200).json();
    assert_eq!(s["user"]["handle"], "bob");
    assert_eq!(s["device_id"], "dev_magic");
    // The development tokens are gone with the built-in validator.
    Client::raw(base, "tok-alice")
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    Client::raw(base, "expired")
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenExpired);
    let d = spell.without_token().get("/.well-known/parla").await.json();
    let methods = d["auth"]["methods"].as_array().unwrap();
    assert!(
        methods.contains(&json!("spell")),
        "the validator describes itself"
    );
}

// ----------------------------------------------------------- Authenticator

struct OpenSesame;

impl Authenticator<dyn Storage> for OpenSesame {
    fn methods(&self) -> Vec<String> {
        vec!["sesame".into()]
    }
    fn authenticate<'a>(
        &'a self,
        org: &'a OrgContext<dyn Storage>,
        form: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, SignIn> {
        Box::pin(async move {
            let user = sql(&*org.storage)
                .find_user_by_login(form.get("identifier").map_or("", String::as_str))
                .ok()
                .flatten();
            match user {
                Some(u) if form.get("password").map(String::as_str) == Some("open sesame") => {
                    SignIn::Accepted {
                        user_id: u.id,
                        second_factor: false,
                    }
                }
                other => SignIn::Rejected {
                    user_id: other.map(|u| u.id),
                },
            }
        })
    }
}

#[tokio::test]
async fn the_authenticator_replaces_the_password_flow() {
    let srv = TestServer::start_built(fast, |b| b.authenticator(Arc::new(OpenSesame))).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    // Discovery lists the method.
    let d = plain(&srv)
        .await
        .without_token()
        .get("/.well-known/parla")
        .await
        .json();
    assert!(
        d["auth"]["methods"]
            .as_array()
            .unwrap()
            .contains(&json!("sesame"))
    );
    // The real password no longer works; the custom credential does.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let r = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(r.status, 401);
    let s = sign_in(&srv, "alice", "open sesame").await;
    // The records name the method that let her in.
    let r = crate::sign_in_records::one(&srv, "sign_in.completed");
    assert_eq!(crate::sign_in_records::id_of(&r, "method"), "sesame");
    let who = s
        .client(&srv)
        .await
        .get("/v1/session")
        .await
        .expect(200)
        .json();
    assert_eq!(who["user"]["handle"], "alice");
}

// ---------------------------------------------------------- PolicyProvider

struct Strict;

impl PolicyProvider for Strict {
    fn adjust(&self, _ctx: &PolicyContext<'_>, mut p: protocol::Policies) -> protocol::Policies {
        p.edit_window_s = Some(7);
        p.can.insert("demo_flag".into(), true);
        p
    }
    fn check(&self, ctx: &PolicyContext<'_>, action: &str) -> Option<String> {
        (action == "delete" && ctx.role == "member")
            .then(|| "Deleting is switched off for members.".to_owned())
    }
}

#[tokio::test]
async fn the_policy_provider_adjusts_policies_and_can_veto() {
    let srv = TestServer::start_built(|_| {}, |b| b.policy_provider(Arc::new(Strict))).await;
    let bob = srv.client("bob").await;
    let policies = bob.bootstrap().await.policies;
    assert_eq!(policies.edit_window_s, Some(7));
    assert!(policies.can("demo_flag"));
    let general = bob.conversation("general").await;
    let m = bob.post(&general.id, "hello").await;
    let r = bob.delete_message(&general.id, m.ts).await;
    let e = r.expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.message, "Deleting is switched off for members.");
    assert_eq!(e.error.detail["policy"], "delete");
    assert_eq!(
        bob.message(&general.id, m.ts).await.text,
        "hello",
        "still there"
    );
    // The owner is not a member: the veto does not apply.
    let alice = srv.client("alice").await;
    let m = alice.post(&general.id, "mine").await;
    alice.delete_message(&general.id, m.ts).await.expect(204);
}

// ------------------------------------------------------------- MessageHook

#[derive(Default)]
struct Words {
    after: Mutex<Vec<String>>,
    seen: Notify,
}

impl MessageHook for Words {
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        mut post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move {
            let t = post.text.clone().unwrap_or_default();
            if t.contains("forbidden") {
                return Err(Rejection::new(
                    "The word \"forbidden\" is not allowed here.",
                ));
            }
            post.text = Some(t.replace("teh", "the"));
            Ok(post)
        })
    }

    fn before_edit<'a>(
        &'a self,
        _ctx: &'a HookContext,
        _current: &'a Message,
        edit: protocol::EditMessage,
    ) -> BoxFuture<'a, Result<protocol::EditMessage, Rejection>> {
        Box::pin(async move {
            if edit
                .text
                .as_deref()
                .is_some_and(|t| t.contains("forbidden"))
            {
                return Err(Rejection::new("Edits may not add the forbidden word."));
            }
            Ok(edit)
        })
    }

    fn before_delete<'a>(
        &'a self,
        _ctx: &'a HookContext,
        message: &'a Message,
    ) -> BoxFuture<'a, Result<(), Rejection>> {
        Box::pin(async move {
            // The content is still present when the hook looks at it.
            if message.text.contains("keep") {
                return Err(Rejection::new("This message is kept."));
            }
            Ok(())
        })
    }

    fn after_commit<'a>(
        &'a self,
        _ctx: &'a HookContext,
        change: &'a MessageChange,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let line = match change {
                MessageChange::Posted(m) => format!("posted {}", m.text),
                MessageChange::Edited(m) => format!("edited {}", m.text),
                MessageChange::Deleted { .. } => "deleted".to_owned(),
            };
            self.after.lock().unwrap().push(line);
            self.seen.notify_one();
        })
    }
}

#[tokio::test]
async fn a_message_hook_can_reject_transform_and_observe() {
    let hook = Arc::new(Words::default());
    let srv = TestServer::start_built(|_| {}, |b| b.message_hook(hook.clone())).await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    // Rejected, with a clear error for the author, and nothing was stored.
    let before = alice.history(&general.id, "").await.messages.len();
    let e = alice
        .post_resp(&general.id, &json!({"text": "this is forbidden"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(
        e.error.message,
        "The word \"forbidden\" is not allowed here."
    );
    assert_eq!(alice.history(&general.id, "").await.messages.len(), before);
    // Transformed before it commits.
    let m = alice.post(&general.id, "teh cat sat").await;
    assert_eq!(m.text, "the cat sat");
    assert_eq!(alice.message(&general.id, m.ts).await.text, "the cat sat");
    // After-commit observed.
    tokio::time::timeout(WAIT, hook.seen.notified())
        .await
        .unwrap();
    assert!(
        hook.after
            .lock()
            .unwrap()
            .contains(&"posted the cat sat".to_owned())
    );
    // Edits are checked too.
    alice
        .edit_resp(&general.id, m.ts, &json!({"text": "now forbidden"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    alice
        .edit_resp(&general.id, m.ts, &json!({"text": "fine"}))
        .await
        .expect(200);
    // A deletion is vetoed while the content is still there.
    let keep = alice.post(&general.id, "please keep this").await;
    let e = alice.delete_message(&general.id, keep.ts).await;
    assert_eq!(e.error().error.message, "This message is kept.");
    assert_eq!(
        alice.message(&general.id, keep.ts).await.text,
        "please keep this"
    );
    alice.delete_message(&general.id, m.ts).await.expect(204);
}

// ----------------------------------------------------------- EventObserver

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<String>>,
    security: Mutex<Vec<String>>,
}

impl EventObserver for Recorder {
    fn event(&self, e: &ObservedEvent<'_>) {
        self.events.lock().unwrap().push(format!("{e:?}"));
    }
    fn security(&self, name: &str, fields: &[(&str, &str)]) {
        self.security
            .lock()
            .unwrap()
            .push(format!("{name} {fields:?}"));
    }
}

#[tokio::test]
async fn an_event_observer_sees_committed_events_with_ids_only() {
    let rec = Arc::new(Recorder::default());
    let srv = TestServer::start_built(fast, |b| b.event_observer(rec.clone())).await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    alice.post(&general.id, "a very private sentence").await;
    {
        let seen = rec.events.lock().unwrap();
        let line = seen
            .iter()
            .find(|l| l.contains("message_posted"))
            .expect("the post was observed");
        assert!(line.contains(&general.id), "{line}");
        assert!(!line.contains("private sentence"), "ids only: {line}");
    }
    // A failed sign-in reaches the observer as a security entry.
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    b.post(
        "/signin",
        &[
            ("csrf", &p.csrf()),
            ("identifier", "alice"),
            ("password", "not the password"),
        ],
    )
    .await;
    let sec = rec.security.lock().unwrap().clone();
    assert!(
        sec.iter().any(|l| l.starts_with("sign_in_failed")),
        "{sec:?}"
    );
    assert!(sec.iter().all(|l| !l.contains("not the password")));
}

// --------------------------------------------------------------- RouterExt

struct Demo {
    public: bool,
    name: &'static str,
    prefixes: Vec<String>,
}

impl RouterExt for Demo {
    fn name(&self) -> &str {
        self.name
    }
    fn version(&self) -> u32 {
        3
    }
    fn public(&self) -> bool {
        self.public
    }
    fn fixed_prefixes(&self) -> Vec<String> {
        self.prefixes.clone()
    }
    fn router(&self) -> Router {
        Router::new().route(
            "/whoami",
            get(|Extension(r): Extension<ExtRequest>| async move {
                Json(json!({
                    "user": r.principal.map(|p| p.user_id),
                    "org": r.org_id,
                }))
            }),
        )
    }
}

fn demo(name: &'static str, public: bool, prefixes: &[&str]) -> Arc<Demo> {
    Arc::new(Demo {
        public,
        name,
        prefixes: prefixes.iter().map(|p| (*p).to_owned()).collect(),
    })
}

#[tokio::test]
async fn a_router_extension_mounts_routes_and_appears_in_discovery() {
    let srv = TestServer::start_built(
        |_| {},
        |b| {
            b.router_ext(demo("com.example.demo", false, &["/demo-fixed"]))
                .router_ext(demo("com.example.open-door", true, &[]))
        },
    )
    .await;
    let alice = srv.client("alice").await;
    // Behind the bearer token, with the caller handed over.
    let anon = alice.without_token();
    anon.get("/v1/ext/com.example.demo/whoami")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    let r = alice
        .get("/v1/ext/com.example.demo/whoami")
        .await
        .expect(200)
        .json();
    assert_eq!(r["user"], json!(alice.user_id));
    // The fixed prefix answers with the same rule.
    anon.get("/demo-fixed/whoami").await.expect(401);
    let r = alice.get("/demo-fixed/whoami").await.expect(200).json();
    assert_eq!(r["user"], json!(alice.user_id));
    // A public extension takes anonymous callers.
    let r = anon
        .get("/v1/ext/com.example.open-door/whoami")
        .await
        .expect(200)
        .json();
    assert!(r["user"].is_null());
    assert!(r["org"].is_string());
    // Unknown extension paths are plain 404s.
    alice
        .get("/v1/ext/com.example.nothing/whoami")
        .await
        .expect(404);
    // Discovery lists them.
    let d = anon.get("/.well-known/parla").await.json();
    let ext = d["extensions"].as_array().unwrap();
    let demo = ext
        .iter()
        .find(|e| e["name"] == "com.example.demo")
        .unwrap();
    assert_eq!(demo["version"], 3);
    assert!(
        demo["url"]
            .as_str()
            .unwrap()
            .ends_with("/v1/ext/com.example.demo")
    );
    assert!(ext.iter().any(|e| e["name"] == "com.example.open-door"));
}

#[test]
fn a_bad_extension_is_refused_at_start() {
    let try_build = |exts: Vec<Arc<Demo>>| {
        let d = tempfile::tempdir().unwrap();
        let mut b = Server::builder(server_http::Config::new("http://127.0.0.1:1", d.path()));
        for e in exts {
            b = b.router_ext(e);
        }
        b.build().err()
    };
    for (exts, what) in [
        (
            vec![demo("com.example.x", false, &["/oauth/extra"])],
            "collides",
        ),
        (
            vec![demo("com.example.x", false, &["/v1/more"])],
            "collides",
        ),
        (vec![demo("Bad Name", false, &[])], "extension name"),
        (
            vec![
                demo("com.example.x", false, &[]),
                demo("com.example.x", false, &[]),
            ],
            "twice",
        ),
        (vec![demo("com.example.x", false, &["relative"])], "prefix"),
        (
            vec![
                demo("com.example.a", false, &["/same"]),
                demo("com.example.b", false, &["/same"]),
            ],
            "twice",
        ),
    ] {
        let e = try_build(exts).expect("refused");
        assert!(e.contains(what), "{e}");
    }
    assert!(try_build(vec![demo("com.example.fine", false, &["/fine-prefix"])]).is_none());
}

/// Why a server with a route extension of this name does not start.
fn start_error(name: &'static str) -> Option<String> {
    let d = tempfile::tempdir().unwrap();
    Server::builder(server_http::Config::new("http://127.0.0.1:1", d.path()))
        .router_ext(demo(name, false, &[]))
        .build()
        .err()
}

/// A name of exactly `len` characters: `com.`, a label of 63 and the rest.
fn long_name(len: usize) -> &'static str {
    let name = format!("com.{}.{}", "a".repeat(63), "b".repeat(len - 68));
    assert_eq!(name.len(), len);
    name.leak()
}

#[test]
fn an_extension_name_is_reverse_dns() {
    for good in [
        "com.example.audit",
        "com.my-org.audit",
        "dev.parla.e2ee",
        "com.example-company.compliance-export",
        long_name(96),
    ] {
        assert_eq!(start_error(good), None, "{good}");
    }
    for bad in [
        "",
        ".",
        "com.",
        ".com.example",
        "com.example.",
        "com..example",
        "Com.example",
        "com.Example",
        "com/example",
        "com.example/audit",
        "com%2Eexample",
        "com.example%2faudit",
        "com.example_audit",
        "1com.example",
        "com.-example",
        "com.example-",
        "com-.example",
        format!("com.{}", "a".repeat(64)).leak(),
        long_name(97),
    ] {
        let e = start_error(bad).expect(bad);
        assert!(e.contains("extension name"), "{bad}: {e}");
    }
}

#[test]
fn an_undotted_extension_name_is_refused_as_reserved() {
    let e = start_error("audit").expect("refused");
    assert!(e.contains("reserved for the core"), "{e}");
}

#[tokio::test]
async fn a_dotted_extension_is_routed_and_listed() {
    assert_eq!(start_error("com.example.audit"), None);
    let srv = TestServer::start_built(
        |_| {},
        |b| b.router_ext(demo("com.example.audit", false, &[])),
    )
    .await;
    let alice = srv.client("alice").await;
    let r = alice
        .get("/v1/ext/com.example.audit/whoami")
        .await
        .expect(200)
        .json();
    assert_eq!(r["user"], json!(alice.user_id));
    for other in [
        "com%2Eexample%2Eaudit",
        "com%2eexample%2eaudit",
        "com%2Fexample%2Faudit",
        "com/example/audit",
        "Com.Example.Audit",
        ".com.example.audit",
        "com.example.audit.",
        "com..example.audit",
    ] {
        alice
            .get(&format!("/v1/ext/{other}/whoami"))
            .await
            .expect(404);
    }
    let d = alice.without_token().get("/.well-known/parla").await.json();
    let listed = d["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "com.example.audit")
        .expect("listed");
    assert!(
        listed["url"]
            .as_str()
            .unwrap()
            .ends_with("/v1/ext/com.example.audit")
    );
}

/// The status line of a `GET` sent as written: an HTTP client would resolve
/// `..` before sending.
async fn raw_get(base: &str, path: &str, token: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = base.strip_prefix("http://").unwrap();
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\
         Connection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = vec![];
    s.read_to_end(&mut out).await.unwrap();
    String::from_utf8_lossy(&out)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn dot_segments_in_a_path_do_not_reach_another_extension() {
    let srv = TestServer::start_built(
        |_| {},
        |b| {
            b.router_ext(demo("com.a", false, &[]))
                .router_ext(demo("com.d", false, &[]))
        },
    )
    .await;
    let alice = srv.client("alice").await;
    let token = alice.token.as_str();
    let ok = raw_get(&srv.base, "/v1/ext/com.d/whoami", token).await;
    assert!(ok.contains("200"), "{ok}");
    for path in [
        "/v1/ext/com.a/../com.d/whoami",
        "/v1/ext/com.a/%2e%2e/com.d/whoami",
    ] {
        let line = raw_get(&srv.base, path, token).await;
        assert!(line.contains("404"), "{path}: {line}");
    }
}

// ------------------------------------------------------------- KeyProvider

struct Fixed;

impl KeyProvider for Fixed {
    fn enabled(&self) -> bool {
        true
    }
    fn current(&self, _org: &str) -> Option<u32> {
        Some(1)
    }
    fn data_key(&self, _org: &str, _id: u32, purpose: &str) -> Result<DataKey, KeyError> {
        let mut k = [9u8; 32];
        k[0] = purpose.len() as u8;
        Ok(DataKey::new(k))
    }
}

#[tokio::test]
async fn a_key_provider_of_the_callers_encrypts_files_and_secrets() {
    let srv = TestServer::start_built(fast, |b| b.key_provider(Arc::new(Fixed))).await;
    let alice = srv.client("alice").await;
    let content = b"SEAMS-CANARY-plaintext ".repeat(300);
    let f = alice.upload("n.txt", "text/plain", content.clone()).await;
    assert_eq!(alice.content_resp(&f.id, "", &[]).await.body, content);
    for p in walk(&srv.dir.path().join("files")) {
        let bytes = std::fs::read(p).unwrap();
        assert!(!bytes.windows(12).any(|w| w == b"SEAMS-CANARY"));
    }
    give_password(&srv, "alice", GOOD_PASSWORD);
    sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let st = srv.storage();
    let h = sql(&*st)
        .credential(&user_id(&srv, "alice"), "password")
        .unwrap()
        .unwrap();
    assert!(
        h.starts_with("pp1:1:"),
        "the pepper comes from the provider"
    );
}

fn walk(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out
}

// ----------------------------------------------------------------- Storage

#[tokio::test]
async fn the_storage_can_be_supplied_by_the_caller() {
    let d = tempfile::tempdir().unwrap();
    let s = Arc::new(
        SqliteStorage::open(d.path().join("elsewhere.db"), OpenOptions::default()).unwrap(),
    );
    s.create_org("Brought Along").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let u = s.create_user(common::new_user("alice")).unwrap();
    s.add_workspace_member(&ws, &u.id, "owner").unwrap();
    let srv = TestServer::start_built(
        |c| c.dev_tokens = vec![("tok-alice".into(), "alice".into())],
        |b| b.storage(s.clone() as Arc<dyn Storage>),
    )
    .await;
    let alice = srv.client("alice").await;
    let d = alice.without_token().get("/.well-known/parla").await.json();
    assert_eq!(d["organisation"]["name"], "Brought Along");
    // The server wrote to it, not to a database in its data directory.
    let c = alice.create_channel("lounge", "channel", &[]).await;
    alice.post(&c.id, "stored there").await;
    assert!(!srv.dir.path().join("org.db").exists());
    let got = s.history(&ws, &u.id, &c.id, &Default::default()).unwrap();
    assert!(got.messages.iter().any(|m| m.text == "stored there"));
}

// --------------------------------------------------------------- BlobStore

#[derive(Default)]
struct MemBlobs {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    puts: AtomicUsize,
}

impl BlobStore for MemBlobs {
    fn put<'a>(
        &'a self,
        mut body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            use futures_util::StreamExt;
            let mut all = vec![];
            while let Some(c) = body.next().await {
                all.extend_from_slice(&c?);
                if all.len() as u64 > max {
                    return Err(BlobError::TooLarge);
                }
            }
            if exact.is_some_and(|e| e != all.len() as u64) {
                return Err(BlobError::SizeMismatch);
            }
            self.puts.fetch_add(1, Ordering::SeqCst);
            let key = server_http::auth::tokens::hex(&Sha256::digest(&all));
            let head = all[..all.len().min(parla_server_ext::HEAD_BYTES)].to_vec();
            let size = all.len() as u64;
            self.files.lock().unwrap().insert(key.clone(), all);
            Ok(BlobPut { key, size, head })
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        Box::pin(async move {
            let all = self
                .files
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .ok_or(BlobError::NotFound)?;
            let total = all.len() as u64;
            let (s, e) = range.map_or((0, total), |(s, e)| (s.min(total), e.min(total)));
            let e = e.max(s);
            Ok(BlobRead {
                total,
                start: s,
                end: e,
                body: server_http::blob::body_of(all[s as usize..e as usize].to_vec()),
            })
        })
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.files.lock().unwrap().remove(key);
        Ok(())
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        Ok(self.files.lock().unwrap().contains_key(key))
    }
}

#[tokio::test]
async fn a_blob_store_of_the_callers_holds_the_files() {
    let blobs = Arc::new(MemBlobs::default());
    let srv = TestServer::start_built(|_| {}, |b| b.blob_store(blobs.clone())).await;
    let alice = srv.client("alice").await;
    let f = alice
        .upload("n.txt", "text/plain", b"in memory".to_vec())
        .await;
    assert_eq!(alice.content_resp(&f.id, "", &[]).await.body, b"in memory");
    assert!(blobs.puts.load(Ordering::SeqCst) >= 1);
    assert_eq!(blobs.files.lock().unwrap().len(), 1);
    assert!(
        walk(&srv.dir.path().join("files")).is_empty(),
        "nothing on disk"
    );
}

// --------------------------------------------------------------------- Bus

struct Counting {
    inner: LocalBus,
    durable: AtomicUsize,
}

impl parla_server_ext::Bus<BusMessage> for Counting {
    fn publish(&self, msg: BusMessage) {
        if matches!(msg, BusMessage::Durable { .. }) {
            self.durable.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.publish(msg);
    }
    fn attach(&self, sink: Arc<dyn parla_server_ext::BusSink<BusMessage>>) {
        self.inner.attach(sink);
    }
}

#[tokio::test]
async fn the_bus_carries_events_to_the_sockets_through_the_callers_transport() {
    let bus = Arc::new(Counting {
        inner: LocalBus::default(),
        durable: AtomicUsize::new(0),
    });
    let srv = TestServer::start_built(|_| {}, |b| b.bus(bus.clone())).await;
    let alice = srv.client("alice").await;
    let bob = srv.client("bob").await;
    let general = alice.conversation("general").await;
    let mut ws = bob.events(None, None).await;
    let _ = ws.hello().await;
    alice.post(&general.id, "over the bus").await;
    let e = ws.event().await;
    assert!(
        common::http::event_type(&e.event).contains("message"),
        "{e:?}"
    );
    assert!(bus.durable.load(Ordering::SeqCst) >= 1);
}

// -------------------------------------------------------------- MediaServer

struct Sfu;

impl MediaServer for Sfu {
    fn enabled(&self) -> bool {
        true
    }
    fn join<'a>(
        &'a self,
        room: &'a str,
        user: &'a str,
        can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>> {
        Box::pin(async move {
            Ok(MediaJoin {
                url: "wss://media.example.test".into(),
                token: format!("{room}:{user}:{can_publish}"),
                expires_us: 1,
            })
        })
    }
}

#[tokio::test]
async fn the_media_server_is_held_and_defaults_to_none() {
    // The consumer (calls) is a later stage: here the seam is the built-in
    // or the caller's, held by the state.
    let none = TestServer::start().await;
    assert!(!none.state.seams.media.enabled());
    assert_eq!(
        none.state.seams.media.join("r", "u", true).await,
        Err(MediaError::Unavailable)
    );
    let srv = TestServer::start_built(|_| {}, |b| b.media_server(Arc::new(Sfu))).await;
    assert!(srv.state.seams.media.enabled());
    let j = srv
        .state
        .seams
        .media
        .join("call_1", "u_1", false)
        .await
        .unwrap();
    assert_eq!(j.token, "call_1:u_1:false");
}

/// An external media server that fails when it is told to end someone's media.
#[derive(Default)]
struct Failing {
    removed: Mutex<Vec<(String, String)>>,
}

impl MediaServer for Failing {
    fn enabled(&self) -> bool {
        true
    }
    fn join<'a>(
        &'a self,
        room: &'a str,
        user: &'a str,
        can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>> {
        Box::pin(async move { Sfu.join(room, user, can_publish).await })
    }
    fn remove(&self, _org: &str, room: &str, user: &str) {
        let who = (room.to_owned(), user.to_owned());
        self.removed.lock().unwrap().push(who);
        panic!("the media server is gone");
    }
}

/// A removal tells an external media server, and one that fails then does not
/// lose the call: it is read again, and the others hear of it.
#[tokio::test]
async fn a_media_server_that_fails_on_a_removal_does_not_lose_the_call() {
    let media = Arc::new(Failing::default());
    let srv = TestServer::start().await;
    srv.state.features.use_media(media.clone());
    let a = plain(&srv).await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    b.call_action(&call, "join").await.expect(200);
    let mut live = a.live().await;
    quiet(&mut live).await;

    // The failure takes this request's connection with it.
    let path = format!("/calls/{call}/participants/{}", b.user_id);
    let host = plain(&srv).await;
    let _ = tokio::spawn(async move { host.wdelete(&path).await.status }).await;
    assert_eq!(
        *media.removed.lock().unwrap(),
        [(call.clone(), b.user_id.clone())]
    );

    let mut heard = false;
    while !heard {
        let Got::Frame(f) = live.next(WAIT).await else {
            panic!("nobody heard of the call again");
        };
        heard = has(&events_of(&[f]), "call_updated");
    }
}

// --------------------------------------------------------------- JobSource

struct Tick {
    armed: AtomicBool,
    ran: AtomicBool,
    wake: Arc<Notify>,
    done: Arc<Notify>,
    target: OnceLock<(String, String, String)>,
}

impl JobSource<dyn Storage> for Tick {
    fn name(&self) -> &str {
        "tick"
    }
    fn next_due_us(&self, now_us: u64) -> Option<u64> {
        (self.armed.load(Ordering::SeqCst) && !self.ran.load(Ordering::SeqCst)).then_some(now_us)
    }
    fn run<'a>(&'a self, org: &'a OrgContext<dyn Storage>, _now: u64) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let (ws, user, conv) = self.target.get().unwrap().clone();
            org.storage
                .post_message(
                    &ws,
                    &user,
                    &conv,
                    PostMessage::text("tick from a job source"),
                )
                .unwrap();
            self.ran.store(true, Ordering::SeqCst);
            self.done.notify_one();
        })
    }
    fn waker(&self) -> Option<Arc<Notify>> {
        Some(self.wake.clone())
    }
}

#[tokio::test]
async fn a_job_source_is_run_when_it_is_due_and_not_before() {
    let tick = Arc::new(Tick {
        armed: AtomicBool::new(false),
        ran: AtomicBool::new(false),
        wake: Arc::new(Notify::new()),
        done: Arc::new(Notify::new()),
        target: OnceLock::new(),
    });
    let srv = TestServer::start_built(|_| {}, |b| b.job_source(tick.clone())).await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    // Not due: the source sleeps and nothing happens.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!tick.ran.load(Ordering::SeqCst));
    let mut ws = alice.events(None, None).await;
    let _ = ws.hello().await;
    tick.target
        .set((alice.ws.clone(), alice.user_id.clone(), general.id.clone()))
        .unwrap();
    // Due now: the source wakes the scheduler and runs.
    tick.armed.store(true, Ordering::SeqCst);
    tick.wake.notify_one();
    tokio::time::timeout(WAIT, tick.done.notified())
        .await
        .unwrap();
    let e = ws.event().await;
    assert!(common::http::event_type(&e.event).contains("message"));
    let texts: Vec<String> = alice
        .history(&general.id, "")
        .await
        .messages
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert!(texts.contains(&"tick from a job source".to_owned()));
}

// ------------------------------------------------------- ConversationHome

/// Conversations that live in another storage handle (spec 8.11 option 2).
struct Shared {
    conversation: OnceLock<String>,
    storage: Arc<dyn Storage>,
}

impl ConversationHome<dyn Storage> for Shared {
    fn home(&self, _org_id: &str, conversation_id: &str) -> Option<Arc<dyn Storage>> {
        self.conversation
            .get()
            .is_some_and(|c| c == conversation_id)
            .then(|| self.storage.clone())
    }
}

/// A second database with the same ids, as a shared conversation database of
/// two organisations of one server would have (test only).
fn copy_db(from: &std::path::Path, to: &std::path::Path) {
    let src = rusqlite::Connection::open(from).unwrap();
    let mut dst = rusqlite::Connection::open(to).unwrap();
    rusqlite::backup::Backup::new(&src, &mut dst)
        .unwrap()
        .run_to_completion(5, Duration::from_millis(10), None)
        .unwrap();
}

#[tokio::test]
async fn the_built_in_conversation_home_answers_none() {
    let srv = TestServer::start().await;
    let org = srv.state.resolver.resolve(None, "/").unwrap();
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    assert!(
        srv.state
            .seams
            .conversation_home
            .home(&org.org_id, &general.id)
            .is_none()
    );
    assert!(Arc::ptr_eq(
        &srv.state.storage_for(&org, &general.id),
        &org.storage
    ));
}

#[tokio::test]
async fn a_conversation_can_live_in_another_storage() {
    let d = tempfile::tempdir().unwrap();
    let (storage, _org, _tokens) = demo_org(d.path());
    let shared_path = d.path().join("shared.db");
    copy_db(&d.path().join("org.db"), &shared_path);
    let shared = Arc::new(SqliteStorage::open(&shared_path, OpenOptions::default()).unwrap());
    let resolver = Arc::new(Shared {
        conversation: OnceLock::new(),
        storage: shared.clone() as Arc<dyn Storage>,
    });
    let srv = TestServer::start_built(
        |_| {},
        |b| {
            b.storage(storage.clone() as Arc<dyn Storage>)
                .conversation_home(resolver.clone())
        },
    )
    .await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    resolver.conversation.set(general.id.clone()).unwrap();
    let (ws, user) = (alice.ws.clone(), alice.user_id.clone());
    let all = |s: &Arc<SqliteStorage>| {
        s.history(&ws, &user, &general.id, &Default::default())
            .unwrap()
            .messages
    };

    // A post lands in the shared storage, not the organisation's.
    let m = alice.post(&general.id, "shared words").await;
    assert!(all(&shared).iter().any(|x| x.text == "shared words"));
    assert!(!all(&storage).iter().any(|x| x.text == "shared words"));
    assert!(storage.get_message(&ws, &user, &general.id, m.ts).is_err());

    // History, one message, edit, reactions and the thread list follow it.
    assert!(
        alice
            .history(&general.id, "")
            .await
            .messages
            .iter()
            .any(|x| x.ts == m.ts)
    );
    assert_eq!(alice.message(&general.id, m.ts).await.text, "shared words");
    alice
        .edit_resp(&general.id, m.ts, &json!({"text": "shared edited"}))
        .await
        .expect(200);
    assert_eq!(
        shared
            .get_message(&ws, &user, &general.id, m.ts)
            .unwrap()
            .text,
        "shared edited"
    );
    alice.react(&general.id, m.ts, ":eyes:").await.expect(204);
    assert_eq!(
        alice.message(&general.id, m.ts).await.reactions[0].emoji,
        ":eyes:"
    );
    let root = alice.post(&general.id, "shared root").await;
    let reply = alice.reply(&general.id, root.ts, "shared reply").await;
    assert!(
        alice
            .thread(&general.id, root.ts)
            .await
            .messages
            .iter()
            .any(|x| x.ts == reply.ts)
    );

    // Fetching one conversation follows the home too.
    shared
        .patch_conversation(
            &ws,
            &user,
            &general.id,
            protocol::PatchConversation {
                topic: Some("shared topic".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let one: protocol::Conversation = alice
        .get(&alice.wpath(&format!("/conversations/{}", general.id)))
        .await
        .expect(200)
        .typed();
    assert_eq!(one.topic, "shared topic");

    // Deleting follows it, and a conversation nobody claims stays in the
    // organisation's own storage.
    alice.delete_message(&general.id, m.ts).await.expect(204);
    assert!(all(&shared).iter().all(|x| x.ts != m.ts));
    let random = alice.conversation("random").await;
    let other = alice.post(&random.id, "org words").await;
    assert!(
        storage
            .get_message(&ws, &user, &random.id, other.ts)
            .is_ok()
    );
    assert!(
        shared
            .get_message(&ws, &user, &random.id, other.ts)
            .is_err()
    );
    assert!(
        alice
            .history(&random.id, "")
            .await
            .messages
            .iter()
            .any(|x| x.text == "org words")
    );
}

// ------------------------------------------------------------------- parts

mod parts {
    use super::*;
    use common::convs_people::{SEC, T0, clock};
    use common::kept::{texts, wait_newest};
    use server_http::seams::{Part, Parts};

    async fn status_of(srv: &TestServer, method: reqwest::Method, path: &str) -> u16 {
        reqwest::Client::new()
            .request(method, format!("{}{path}", srv.base))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    #[tokio::test]
    async fn all_parts_is_the_default() {
        let srv = TestServer::start_built(|_| {}, |b| b).await;
        let a = srv.client("alice").await;
        a.get("/v1/session").await.expect(200);
        a.events(None, None).await;
        assert_eq!(status_of(&srv, reqwest::Method::GET, "/healthz").await, 200);
        assert_ne!(
            status_of(&srv, reqwest::Method::POST, "/oauth/token").await,
            404
        );
        assert!(Parts::default().contains(Part::Events));
        assert!(Parts::all().without(Part::Jobs).contains(Part::Api));
        assert!(!Parts::all().without(Part::Jobs).contains(Part::Jobs));
    }

    #[tokio::test]
    async fn a_server_without_events_refuses_the_socket_but_serves_the_api() {
        let srv =
            TestServer::start_built(|_| {}, |b| b.parts(Parts::all().without(Part::Events))).await;
        let a = srv.client("alice").await;
        a.get("/v1/session").await.expect(200);
        let g = a.conversation("general").await;
        a.post(&g.id, "still posting").await;
        assert!(a.try_events(None, None).await.is_err());
        a.get(&a.wpath("/events"))
            .await
            .expect_error(404, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn a_part_that_is_off_answers_404_for_its_routes() {
        let srv = TestServer::start_built(
            |_| {},
            |b| b.parts(Parts::all().without(Part::Ops).without(Part::Identity)),
        )
        .await;
        assert_eq!(status_of(&srv, reqwest::Method::GET, "/healthz").await, 404);
        assert_eq!(status_of(&srv, reqwest::Method::GET, "/metrics").await, 404);
        assert_eq!(
            status_of(&srv, reqwest::Method::POST, "/oauth/token").await,
            404
        );
        assert_eq!(status_of(&srv, reqwest::Method::GET, "/signin").await, 404);
        // The API stays up.
        srv.client("alice")
            .await
            .get("/v1/session")
            .await
            .expect(200);

        let srv = TestServer::start_built(
            |_| {},
            |b| b.parts(Parts::none().with(Part::Ops).with(Part::Identity)),
        )
        .await;
        assert_eq!(status_of(&srv, reqwest::Method::GET, "/healthz").await, 200);
        assert_eq!(
            status_of(&srv, reqwest::Method::GET, "/v1/session").await,
            404
        );
    }

    #[tokio::test]
    async fn a_server_without_jobs_never_runs_a_due_job() {
        let clk = clock();
        let srv = TestServer::start_built(
            |_| {},
            |b| b.clock(clk.clone()).parts(Parts::all().without(Part::Jobs)),
        )
        .await;
        let a = srv.client("alice").await;
        let g = a.conversation("general").await;
        a.sched_new(&g.id, "later", T0 + 60 * SEC).await.expect(201);
        srv.advance(&clk, 3600);
        assert!(!wait_newest(&a, &g.id, "later").await);
        assert!(!texts(&a, &g.id).await.contains(&"later".to_owned()));
    }

    #[tokio::test]
    async fn a_server_with_jobs_runs_the_same_due_job() {
        let clk = clock();
        let srv = TestServer::start_built(|_| {}, |b| b.clock(clk.clone())).await;
        let a = srv.client("alice").await;
        let g = a.conversation("general").await;
        a.sched_new(&g.id, "later", T0 + 60 * SEC).await.expect(201);
        srv.advance(&clk, 3600);
        assert!(wait_newest(&a, &g.id, "later").await);
    }
}

struct VetoWords;

impl MessageHook for VetoWords {
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        mut post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move {
            let t = post.text.clone().unwrap_or_default();
            if t.contains("forbidden") {
                return Err(Rejection::new(
                    "The word \"forbidden\" is not allowed here.",
                ));
            }
            post.text = Some(t.replace("teh", "the"));
            Ok(post)
        })
    }
}

async fn hooked(clk: Option<Arc<server_http::store::ManualClock>>) -> TestServer {
    let hook = Arc::new(VetoWords);
    match clk {
        None => TestServer::start_built(|_| {}, |b| b.message_hook(hook)).await,
        Some(c) => TestServer::start_built(|_| {}, |b| b.message_hook(hook).clock(c)).await,
    }
}

async fn texts_of(c: &Client, conv: &str) -> Vec<String> {
    c.history(conv, "")
        .await
        .messages
        .into_iter()
        .map(|m| m.text)
        .collect()
}

#[tokio::test]
async fn scheduled_sends_run_the_hooks_and_a_veto_marks_them_failed() {
    let clk = clock();
    let srv = hooked(Some(clk.clone())).await;
    srv.state.start_background();
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let mut wa = a.live().await;
    a.sched_new(&g.id, "teh plan", T0 + 60 * SEC)
        .await
        .expect(201);
    a.sched_new(&g.id, "a forbidden plan", T0 + 61 * SEC)
        .await
        .expect(201);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 120);
    let evs = events_of(&quiet(&mut wa).await);
    let texts = texts_of(&a, &g.id).await;
    assert!(
        texts.contains(&"the plan".to_owned()),
        "transformed: {texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("forbidden")), "{texts:?}");
    // The vetoed one stays listed as failed, with the reason, and the
    // author's sockets were told.
    let list = a.sched_list().await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["failed"], true);
    assert!(
        list[0]["failure"].as_str().unwrap().contains("not allowed"),
        "{list:?}"
    );
    assert!(has(&evs, "scheduled_changed"));
    // Not retried.
    srv.advance(&clk, 3600);
    assert!(
        !texts_of(&a, &g.id)
            .await
            .iter()
            .any(|t| t.contains("forbidden"))
    );
}

#[tokio::test]
async fn webhook_posts_run_the_hooks() {
    let srv = hooked(None).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let r = a
        .post_json(
            &a.wpath("/webhooks"),
            &json!({"conversation": g.id, "name": "Bot"}),
        )
        .await;
    r.expect(201);
    let url = r.json()["url"].as_str().unwrap().to_owned();
    let path = url.strip_prefix(&a.base).unwrap().to_owned();
    let anon = a.without_token();
    anon.post_json(&path, &json!({"text": "forbidden news"}))
        .await
        .expect(400);
    anon.post_json(&path, &json!({"text": "teh news"}))
        .await
        .expect(201);
    let texts = texts_of(&a, &g.id).await;
    assert!(texts.contains(&"the news".to_owned()), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("forbidden")));
}

#[tokio::test]
async fn forwarded_posts_run_the_hooks() {
    let srv = hooked(None).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let leads = a.conversation("leads").await;
    let src = a.post(&leads.id, "original").await;
    a.post_resp(
        &g.id,
        &json!({"text": "forbidden fwd", "forwarded": {"conversation": leads.id, "ts": src.ts}}),
    )
    .await
    .expect(400);
    let ok = a
        .post_resp(
            &g.id,
            &json!({"text": "teh fwd", "forwarded": {"conversation": leads.id, "ts": src.ts}}),
        )
        .await;
    ok.expect(201);
    assert_eq!(ok.json()["text"], "the fwd");
}

#[tokio::test]
async fn polls_run_the_hooks_on_the_question_and_every_option() {
    let hook = Arc::new(Words::default());
    let srv = TestServer::start_built(|_| {}, |b| b.message_hook(hook.clone())).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let path = format!("/conversations/{}/polls", g.id);
    let before = texts_of(&a, &g.id).await;
    for body in [
        json!({"question": "a forbidden question", "options": ["yes", "no"]}),
        json!({"question": "lunch?", "options": ["yes", "forbidden"]}),
    ] {
        let e = a
            .wpost(&path, &body)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(
            e.error.message,
            "The word \"forbidden\" is not allowed here."
        );
    }
    assert_eq!(texts_of(&a, &g.id).await, before, "nothing was stored");
    // A rewrite applies, and the accepted poll is observed after commit.
    let m = a
        .wpost(
            &path,
            &json!({"question": "teh lunch?", "options": ["teh soup", "bread"]}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(m["text"], "the lunch?");
    assert!(
        m.to_string().contains("\"the soup\""),
        "option rewritten: {m}"
    );
    tokio::time::timeout(WAIT, hook.seen.notified())
        .await
        .unwrap();
    assert_eq!(*hook.after.lock().unwrap(), ["posted the lunch?"]);
}

#[tokio::test]
async fn sending_a_scheduled_message_now_runs_the_hooks() {
    let clk = clock();
    let hook = Arc::new(Words::default());
    let srv =
        TestServer::start_built(|_| {}, |b| b.message_hook(hook.clone()).clock(clk.clone())).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let send = async |text: &str| {
        let s = a
            .sched_new(&g.id, text, T0 + 600 * SEC)
            .await
            .expect(201)
            .json();
        let id = s["id"].as_str().unwrap();
        a.post_json(&a.wpath(&format!("/scheduled/{id}/send")), &json!({}))
            .await
    };
    let e = send("a forbidden plan")
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(
        e.error.message,
        "The word \"forbidden\" is not allowed here."
    );
    assert!(
        !texts_of(&a, &g.id)
            .await
            .iter()
            .any(|t| t.contains("forbidden"))
    );
    assert_eq!(a.sched_list().await.len(), 1, "it stays listed");
    let m = send("teh plan").await.expect(201).json();
    assert_eq!(m["text"], "the plan");
    tokio::time::timeout(WAIT, hook.seen.notified())
        .await
        .unwrap();
    assert_eq!(*hook.after.lock().unwrap(), ["posted the plan"]);
}

struct NoForbidden;

impl MessageHook for NoForbidden {
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move {
            if serde_json::to_string(&post).unwrap().contains("forbidden") {
                Err(Rejection::new("no"))
            } else {
                Ok(post)
            }
        })
    }
}

async fn hooked_no_forbidden() -> TestServer {
    TestServer::start_built(fast, |b| b.message_hook(Arc::new(NoForbidden))).await
}

async fn texts(c: &Client, conv: &str) -> String {
    serde_json::to_string(&c.history(conv, "limit=50").await.messages).unwrap()
}

#[tokio::test]
async fn me_and_shrug_go_through_the_post_hooks() {
    let srv = hooked_no_forbidden().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for name in ["me", "shrug"] {
        let r = a
            .wpost(
                &format!("/commands/{name}/invoke"),
                &json!({ "conversation": g.id, "text": "forbidden thing" }),
            )
            .await;
        assert_eq!(r.status, 400, "{name}");
    }
    assert!(!texts(&a, &g.id).await.contains("forbidden"));
}

#[tokio::test]
async fn an_in_channel_bot_answer_goes_through_the_post_hooks() {
    let srv = hooked_no_forbidden().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    bot.wpost(
        "/commands",
        &json!({ "name": "deploy", "description": "d" }),
    )
    .await
    .expect(201);
    let mut bot_ev = bot.live().await;
    a.wpost(
        "/commands/deploy/invoke",
        &json!({ "conversation": g.id, "text": "x" }),
    )
    .await
    .expect(202);
    let handle = of_kind(&quiet_jsons(&mut bot_ev).await, "command_invoked")[0]["response"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = bot
        .wpost(
            &format!("/responses/{handle}"),
            &json!({ "mode": "in_channel", "text": "forbidden answer" }),
        )
        .await;
    assert_eq!(r.status, 400);
    assert!(!texts(&a, &g.id).await.contains("forbidden"));
}

#[tokio::test]
async fn an_automatic_reply_goes_through_the_post_hooks() {
    let srv = hooked_no_forbidden().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    a.wpost(
        "/auto-replies",
        &json!({ "phrase": "wifi", "reply": "forbidden reply" }),
    )
    .await
    .expect(201);
    b.post(&g.id, "what is the wifi").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!texts(&a, &g.id).await.contains("forbidden"));
}

/// The first path segment of every route the core registers, read from the
/// source: a new root added without being reserved fails here.
fn core_route_roots() -> std::collections::BTreeSet<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut roots = std::collections::BTreeSet::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let mut rest = text.as_str();
        while let Some(p) = rest.find(".route(") {
            rest = &rest[p + ".route(".len()..];
            let t = rest.trim_start();
            if let Some(t) = t.strip_prefix("\"/") {
                let seg: String = t.chars().take_while(|c| *c != '/' && *c != '"').collect();
                if !seg.is_empty() && !seg.starts_with('{') {
                    roots.insert(seg);
                }
            }
        }
    }
    roots
}

#[test]
fn every_root_the_core_serves_is_reserved_against_extension_prefixes() {
    let roots = core_route_roots();
    assert!(roots.contains("v1"), "the scan found nothing: {roots:?}");
    let missing: Vec<_> = roots
        .iter()
        .filter(|r| !server_http::seams::RESERVED_ROOTS.contains(&r.as_str()))
        .collect();
    assert!(missing.is_empty(), "not reserved: {missing:?}");
}
