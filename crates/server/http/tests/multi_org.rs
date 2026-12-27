//! The server honours its organisation resolver everywhere: a test-only
//! resolver serves two organisations, A and B, by host, each with its own
//! storage. Sign-in, credentials, tokens, mail links and scheduled jobs of one
//! organisation read and write that organisation's storage and no other.
//!
//! Every scenario run with `on_both!` runs on SQLite and, when
//! `PARLA_TEST_POSTGRES_URL` names a server that may create databases, on
//! PostgreSQL (one database per organisation).

use test_support as common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::auth::{Browser, auth_req, authorize_path, cheap, dec, query_of};
use common::http::{Client, TestServer};
use common::pg::TempDb;
use common::smtp::{FakeSmtp, mail_cfg};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use parla_server_ext::{BoxFuture, JobSchedule, OrgContext, OrgResolver};
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::auth::Validator;
use server_http::state::AppState;
use server_http::store::{OpenOptions, SqliteStorage, Storage, SystemClock, sql};
use server_http::{Config, Server};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

const PW_A: &str = "alpha horse battery staple";
const PW_B: &str = "bravo horse battery staple";
const EMAIL_A: &str = "alice-a@example.com";
const EMAIL_B: &str = "alice-b@example.com";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Sqlite,
    Postgres,
}

// ------------------------------------------------------------ the resolver

struct Entry {
    host: &'static str,
    public_url: String,
    ctx: OrgContext<dyn Storage>,
}

/// Serves organisations by `Host` (port ignored). It has no default
/// organisation: `resolve(None, "/")` answers nothing.
struct HostResolver {
    orgs: Vec<Entry>,
    /// How many organisations `org_ids` lists (tests that change the count
    /// of organisations served while the process runs).
    visible: std::sync::atomic::AtomicUsize,
}

impl OrgResolver<dyn Storage> for HostResolver {
    fn resolve(&self, host: Option<&str>, _path: &str) -> Option<OrgContext<dyn Storage>> {
        let h = host?.split(':').next()?;
        self.orgs
            .iter()
            .find(|e| e.host == h)
            .map(|e| e.ctx.clone())
    }
    fn resolve_id(&self, org_id: &str) -> Option<OrgContext<dyn Storage>> {
        self.orgs
            .iter()
            .find(|e| e.ctx.org_id == org_id)
            .map(|e| e.ctx.clone())
    }
    fn org_ids(&self) -> Vec<String> {
        let n = self.visible.load(std::sync::atomic::Ordering::SeqCst);
        self.orgs
            .iter()
            .take(n)
            .map(|e| e.ctx.org_id.clone())
            .collect()
    }
    fn public_url(&self, org_id: &str) -> Option<String> {
        self.orgs
            .iter()
            .find(|e| e.ctx.org_id == org_id)
            .map(|e| e.public_url.clone())
    }
}

// ------------------------------------------------------------ the fixture

/// One organisation as a client sees it: a host name that reaches the shared
/// listener, and the storage behind it.
struct Site {
    name: &'static str,
    host: &'static str,
    public_url: String,
    base: String,
    http: reqwest::Client,
    org_id: String,
    storage: Arc<dyn Storage>,
}

struct World {
    resolver: Arc<HostResolver>,
    a: Site,
    b: Site,
    state: Arc<AppState>,
    watcher: Arc<crate::actions::Watcher>,
    smtp: FakeSmtp,
    /// The lines printed for the operator so far.
    console: tokio::sync::watch::Sender<Vec<String>>,
    _dirs: Vec<tempfile::TempDir>,
    _pg: Vec<TempDb>,
}

fn open_storage(
    backend: Backend,
    dirs: &mut Vec<tempfile::TempDir>,
    pg: &mut Vec<TempDb>,
) -> Arc<dyn Storage> {
    match backend {
        Backend::Sqlite => {
            let d = tempfile::tempdir().unwrap();
            let s = SqliteStorage::open(d.path().join("org.db"), OpenOptions::default()).unwrap();
            dirs.push(d);
            Arc::new(s)
        }
        Backend::Postgres => {
            let db = TempDb::create().expect("a PostgreSQL to test against");
            let mut cfg = db.cfg.clone();
            cfg.pool = 4;
            let s = SqliteStorage::open_pg(&cfg, OpenOptions::default()).unwrap();
            pg.push(db);
            Arc::new(s)
        }
    }
}

impl World {
    /// Two empty organisations behind one listener. `background` starts the
    /// timers and the scheduler; without it requests are served and nothing
    /// runs by itself.
    async fn start(
        backend: Backend,
        background: bool,
        schedule: Option<Arc<dyn JobSchedule>>,
    ) -> Self {
        Self::start_tweaked(backend, background, schedule, |_| {}).await
    }

    async fn start_tweaked(
        backend: Backend,
        background: bool,
        schedule: Option<Arc<dyn JobSchedule>>,
        tweak: impl FnOnce(&mut Config),
    ) -> Self {
        let (mut dirs, mut pg) = (vec![], vec![]);
        let smtp = FakeSmtp::start().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let mut entries = vec![];
        for (host, name) in [("a.example.test", "A"), ("b.example.test", "B")] {
            let storage = open_storage(backend, &mut dirs, &mut pg);
            let org = storage.create_org(&format!("Org {name}")).unwrap();
            entries.push(Entry {
                host,
                public_url: format!("https://{host}"),
                ctx: OrgContext {
                    org_id: org.id,
                    storage,
                },
            });
        }
        let visible = std::sync::atomic::AtomicUsize::new(entries.len());
        let resolver = Arc::new(HostResolver {
            orgs: entries,
            visible,
        });
        let data = tempfile::tempdir().unwrap();
        let mut cfg = Config::new(&format!("http://{addr}"), data.path());
        cfg.auth.argon = cheap();
        cfg.mail = Some(mail_cfg(smtp.port));
        tweak(&mut cfg);
        let clock: Arc<dyn server_http::store::Clock> = Arc::new(SystemClock);
        let mut b = Server::builder(cfg)
            .org_resolver(resolver.clone())
            .token_validator(Arc::new(Validator::per_org(
                resolver.clone(),
                clock.clone(),
                true,
            )));
        if let Some(s) = schedule {
            b = b.job_schedule(s);
        }
        let watcher = Arc::new(crate::actions::Watcher::default());
        b = b.event_observer(watcher.clone());
        let server = b.build().expect("build the server");
        let state = server.state().clone();
        let console = tokio::sync::watch::Sender::new(Vec::<String>::new());
        let c = console.clone();
        state
            .auth
            .set_console(move |l| c.send_modify(|v| v.push(l.to_owned())));
        let router = server.router();
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        if background {
            state.start_background();
        }
        let site = |e: &Entry, name: &'static str| {
            let base = format!("http://{}:{}", e.host, addr.port());
            Site {
                name,
                host: e.host,
                public_url: e.public_url.clone(),
                http: reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .resolve(e.host, addr)
                    .build()
                    .unwrap(),
                base,
                org_id: e.ctx.org_id.clone(),
                storage: e.ctx.storage.clone(),
            }
        };
        let (a, b) = (site(&resolver.orgs[0], "A"), site(&resolver.orgs[1], "B"));
        dirs.push(data);
        Self {
            resolver: resolver.clone(),
            a,
            b,
            state,
            watcher,
            smtp,
            console,
            _dirs: dirs,
            _pg: pg,
        }
    }

    /// The setup token printed for `site`'s organisation, once it is printed:
    /// the setup page may answer first.
    async fn setup_token(&self, site: &Site) -> String {
        let mut console = self.console.subscribe();
        let names = |l: &String| l.contains(&site.org_id);
        let printed = console.wait_for(|lines| lines.iter().any(names));
        let lines = match tokio::time::timeout(Duration::from_secs(10), printed).await {
            Ok(lines) => lines.expect("the console is open").clone(),
            Err(_) => panic!(
                "no setup token printed for {}: {:?}",
                site.name,
                self.console.borrow()
            ),
        };
        let line = lines.iter().rev().find(|l| names(l)).expect("just seen");
        line.rsplit(": ").next().unwrap().trim().to_owned()
    }
}

impl Site {
    fn browser(&self) -> Browser {
        Browser::using(self.http.clone(), &self.base)
    }

    fn bearer(&self, token: &str) -> Client {
        Client {
            http: self.http.clone(),
            base: self.base.clone(),
            token: token.to_owned(),
            ws: String::new(),
            user_id: String::new(),
        }
    }

    fn sql(&self) -> &SqliteStorage {
        sql(&*self.storage)
    }

    fn user_id(&self) -> String {
        self.sql()
            .find_user_by_login("alice")
            .unwrap()
            .expect("the owner exists")
            .id
    }

    /// Everything of sign-in that is visible at storage level.
    fn snapshot(&self) -> Snap {
        let now = SystemClockNow::us();
        let uid = self.sql().find_user_by_login("alice").unwrap();
        Snap {
            users: self.sql().user_count().unwrap(),
            throttle_rows: self.sql().throttle_len().unwrap(),
            challenges: self.sql().auth_state_len("passkey", now).unwrap(),
            setup_token: self.sql().auth_state_get("setup", "token", now).unwrap(),
            devices: uid
                .as_ref()
                .map_or(0, |u| self.sql().list_devices(&u.id).unwrap().len()),
            passkeys: uid
                .as_ref()
                .map_or(0, |u| self.sql().passkeys_of(&u.id).unwrap().len()),
            password: uid
                .as_ref()
                .and_then(|u| self.sql().credential(&u.id, "password").unwrap()),
            mail_jobs: self.sql().jobs_of_kind("mail_send").unwrap(),
        }
    }
}

struct SystemClockNow;
impl SystemClockNow {
    fn us() -> u64 {
        use server_http::store::Clock;
        SystemClock.now_us()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snap {
    users: u64,
    throttle_rows: usize,
    challenges: usize,
    setup_token: Option<String>,
    devices: usize,
    passkeys: usize,
    password: Option<String>,
    mail_jobs: usize,
}

// ---------------------------------------------------------------- flows

/// The setup page and form of `site`, with its own token; returns the status
/// of the form post.
async fn setup(world: &World, site: &Site, email: &str, pw: &str, token: &str) -> u16 {
    let mut b = site.browser();
    let p = b.get("/setup").await;
    assert_eq!(p.status, 200, "{}: {}", site.name, p.body);
    let r = b
        .post(
            "/setup",
            &[
                ("csrf", &p.csrf()),
                ("setup_token", token),
                ("workspace", &format!("Workspace {}", site.name)),
                ("handle", "alice"),
                ("display_name", "Alice"),
                ("email", email),
                ("password", pw),
            ],
        )
        .await;
    let _ = world;
    r.status
}

/// Sets up `site` with the token printed for it.
async fn set_up(world: &World, site: &Site, email: &str, pw: &str) {
    // The page itself opens setup for an organisation that has no owner.
    let p = site.browser().get("/setup").await;
    assert_eq!(p.status, 200, "{}", p.body);
    let token = world.setup_token(site).await;
    assert_eq!(setup(world, site, email, pw, &token).await, 200);
}

#[derive(Debug, Clone)]
struct Tokens {
    access: String,
    refresh: String,
}

/// The browser flow at `site` up to the authorisation code. `Err` carries the
/// status of the sign-in answer when it did not redirect.
async fn login(site: &Site, ident: &str, pw: &str) -> Result<Tokens, u16> {
    let req = auth_req();
    let mut b = site.browser();
    let p = b.get(&authorize_path(&req)).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", ident), ("password", pw)],
        )
        .await;
    if p.status != 303 {
        return Err(p.status);
    }
    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    let q = query_of(&loc);
    assert_eq!(
        q["iss"], site.public_url,
        "the issuer is the organisation's"
    );
    Ok(exchange(site, &q["code"], &req.pkce.verifier, &req.redirect).await)
}

async fn token_post(site: &Site, fields: &[(&str, &str)]) -> (u16, Value) {
    let r = site
        .http
        .post(format!("{}/oauth/token", site.base))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(serde_urlencoded::to_string(fields).unwrap())
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

async fn exchange(site: &Site, code: &str, verifier: &str, redirect: &str) -> Tokens {
    let (st, v) = token_post(
        site,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "parla-desktop"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
            ("device_name", "Test laptop"),
            ("device_kind", "desktop"),
        ],
    )
    .await;
    assert_eq!(st, 200, "{v}");
    Tokens {
        access: v["access_token"].as_str().unwrap().to_owned(),
        refresh: v["refresh_token"].as_str().unwrap().to_owned(),
    }
}

async fn session_status(site: &Site, access: &str) -> u16 {
    site.bearer(access).get("/v1/session").await.status
}

fn six_digits(body: &str) -> String {
    body.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap_or_else(|| panic!("no code in {body}"))
        .to_owned()
}

fn link_in(body: &str, what: &str) -> String {
    body.split_whitespace()
        .find(|w| w.contains(what))
        .unwrap_or_else(|| panic!("no link in {body}"))
        .to_owned()
}

/// Sets both organisations up and signs the owner of each in.
async fn both_set_up(w: &World) -> (Tokens, Tokens) {
    set_up(w, &w.a, EMAIL_A, PW_A).await;
    set_up(w, &w.b, EMAIL_B, PW_B).await;
    let a = login(&w.a, "alice", PW_A).await.expect("A signs in");
    let b = login(&w.b, "alice", PW_B).await.expect("B signs in");
    (a, b)
}

// ---------------------------------------------------------------- tests

async fn setup_is_per_organisation(backend: Backend) {
    let w = World::start(backend, false, None).await;
    // Each organisation has its own token; A's is not B's.
    let _ = w.a.browser().get("/setup").await;
    let _ = w.b.browser().get("/setup").await;
    let (ta, tb) = (w.setup_token(&w.a).await, w.setup_token(&w.b).await);
    assert_ne!(ta, tb, "one token per organisation");
    assert_eq!(
        w.a.snapshot().setup_token.as_deref(),
        Some(ta.as_str()),
        "A's token lives in A's storage"
    );
    assert_eq!(w.b.snapshot().setup_token.as_deref(), Some(tb.as_str()));
    // A's token does not open B's setup.
    assert_eq!(setup(&w, &w.b, EMAIL_B, PW_B, &ta).await, 403);
    assert_eq!(w.b.snapshot().users, 0);
    // Setting A up leaves B's setup open and untouched.
    let before_b = w.b.snapshot();
    assert_eq!(setup(&w, &w.a, EMAIL_A, PW_A, &ta).await, 200);
    let (sa, sb) = (w.a.snapshot(), w.b.snapshot());
    assert_eq!(sa.users, 1);
    assert_eq!(sa.setup_token, None, "A's setup is closed");
    assert_eq!(sb.users, 0, "B has no owner yet");
    assert_eq!(
        sb.setup_token.as_deref(),
        Some(tb.as_str()),
        "B's setup stands"
    );
    assert_eq!(sb.password, before_b.password);
    assert_eq!(w.a.browser().get("/setup").await.status, 404, "A is set up");
    assert_eq!(w.b.browser().get("/setup").await.status, 200);
    // B's own token completes B's setup.
    assert_eq!(setup(&w, &w.b, EMAIL_B, PW_B, &tb).await, 200);
    assert_eq!(w.b.snapshot().users, 1);
    assert_eq!(w.b.snapshot().setup_token, None);
}

async fn password_sign_in_and_tokens_stay_in_their_organisation(backend: Backend) {
    let w = World::start(backend, false, None).await;
    set_up(&w, &w.a, EMAIL_A, PW_A).await;
    set_up(&w, &w.b, EMAIL_B, PW_B).await;
    let b_before = w.b.snapshot();
    let a_before = w.a.snapshot();

    let a = login(&w.a, "alice", PW_A).await.expect("A signs in");
    // A's password is not B's, and the attempt did not go to A's storage.
    assert!(login(&w.b, "alice", PW_A).await.is_err());
    let a_after = w.a.snapshot();
    assert_eq!(a_after.devices, a_before.devices + 1, "A's device");
    assert_eq!(w.b.snapshot().devices, 0);

    // A token is good on its own organisation's host only.
    assert_eq!(session_status(&w.a, &a.access).await, 200);
    assert_eq!(session_status(&w.b, &a.access).await, 401);

    // Refresh on A writes A's storage.
    let (st, v) = token_post(
        &w.a,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "parla-desktop"),
            ("refresh_token", &a.refresh),
        ],
    )
    .await;
    assert_eq!(st, 200, "{v}");
    let fresh = v["access_token"].as_str().unwrap().to_owned();
    assert_eq!(session_status(&w.a, &fresh).await, 200);
    assert_eq!(session_status(&w.b, &fresh).await, 401);
    // A's refresh token means nothing to B.
    let (st, _) = token_post(
        &w.b,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "parla-desktop"),
            ("refresh_token", v["refresh_token"].as_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(st, 400);

    // B never saw any of it: it has no device, no throttle row beyond its
    // own failed attempt, and the same owner and password as before.
    let b_now = w.b.snapshot();
    assert_eq!(b_now.users, b_before.users);
    assert_eq!(b_now.devices, 0);
    assert_eq!(b_now.password, b_before.password);
    assert_eq!(b_now.passkeys, 0);
    // B's own sign-in works and leaves A alone.
    let a_mid = w.a.snapshot();
    let b = login(&w.b, "alice", PW_B).await.expect("B signs in");
    assert_eq!(session_status(&w.b, &b.access).await, 200);
    assert_eq!(session_status(&w.a, &b.access).await, 401);
    let a_end = w.a.snapshot();
    assert_eq!(a_end.devices, a_mid.devices);
    assert_eq!(a_end.throttle_rows, a_mid.throttle_rows);
    assert_eq!(w.b.snapshot().devices, 1);
}

async fn a_lockout_on_one_organisation_does_not_lock_the_other(backend: Backend) {
    let w = World::start(backend, false, None).await;
    set_up(&w, &w.a, EMAIL_A, PW_A).await;
    set_up(&w, &w.b, EMAIL_B, PW_B).await;
    let b_before = w.b.snapshot();
    // Wrong passwords for `alice` on A until the account is locked.
    let mut locked_at = None;
    for n in 1..=20 {
        match login(&w.a, "alice", "not the password").await {
            Err(429) => {
                locked_at = Some(n);
                break;
            }
            Err(_) => {}
            Ok(_) => panic!("a wrong password signed in"),
        }
    }
    assert!(locked_at.is_some(), "A locked the account out");
    assert!(
        w.a.snapshot().throttle_rows > 0,
        "the counters are A's rows"
    );
    // Even the right password waits on A.
    assert_eq!(login(&w.a, "alice", PW_A).await.err(), Some(429));
    // The same login on B is untouched: nothing was counted there, and B signs in.
    assert_eq!(w.b.snapshot().throttle_rows, b_before.throttle_rows);
    let b = login(&w.b, "alice", PW_B)
        .await
        .expect("B is not locked by A's failures");
    assert_eq!(session_status(&w.b, &b.access).await, 200);
    assert_eq!(
        login(&w.a, "alice", PW_A).await.err(),
        Some(429),
        "A stays locked"
    );
}

async fn an_email_code_is_issued_and_spent_in_its_organisation(backend: Backend) {
    let w = World::start(backend, true, None).await;
    let (a, b) = both_set_up(&w).await;
    for (site, t) in [(&w.a, &a), (&w.b, &b)] {
        site.bearer(&t.access)
            .patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
            .await
            .expect(200);
    }
    let b_before = w.b.snapshot();
    // Ask for a code on A, with A's address.
    let mut br = w.a.browser();
    let p = br.get(&authorize_path(&auth_req())).await;
    assert!(p.body.contains("Email me a code"));
    let csrf = p.csrf();
    let asked = br
        .post("/signin/email", &[("csrf", &csrf), ("email", EMAIL_A)])
        .await;
    assert_eq!(asked.status, 200, "{}", asked.body);
    let mail = w.smtp.wait_for(1).await;
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].to, vec![EMAIL_A.to_owned()]);
    let code = six_digits(&mail[0].body);
    // B's address on A's host gets no mail; B's storage saw nothing.
    let mut other = w.a.browser();
    let p = other.get(&authorize_path(&auth_req())).await;
    other
        .post("/signin/email", &[("csrf", &p.csrf()), ("email", EMAIL_B)])
        .await;
    // A's code does not work on B's host, whatever the address.
    let mut onb = w.b.browser();
    let p = onb.get(&authorize_path(&auth_req())).await;
    let wrong = onb
        .post(
            "/signin/email",
            &[("csrf", &p.csrf()), ("email", EMAIL_A), ("code", &code)],
        )
        .await;
    assert_ne!(wrong.status, 303, "A's code signed in on B");
    // On A it works, once.
    let ok = br
        .post(
            "/signin/email",
            &[("csrf", &csrf), ("email", EMAIL_A), ("code", &code)],
        )
        .await;
    assert_eq!(ok.status, 303, "{}", ok.body);
    assert!(ok.location().ends_with("/oauth/continue"));
    let after = w.b.snapshot();
    assert_eq!(after.users, b_before.users);
    assert_eq!(after.devices, b_before.devices);
    assert_eq!(after.password, b_before.password);
    assert_eq!(w.smtp.messages().len(), 1, "no other mail was sent");
}

// ------------------------------------------------------------ passkeys

struct Authn {
    key: SigningKey,
    id: Vec<u8>,
    count: u32,
}

fn cbor_bytes(b: &[u8]) -> Vec<u8> {
    let mut v = vec![0x59];
    v.extend_from_slice(&(b.len() as u16).to_be_bytes());
    v.extend_from_slice(b);
    v
}

impl Authn {
    fn new() -> Self {
        let mut k = [0u8; 32];
        getrandom::fill(&mut k).unwrap();
        let mut id = vec![0u8; 16];
        getrandom::fill(&mut id).unwrap();
        Self {
            key: SigningKey::from_slice(&k).unwrap(),
            id,
            count: 0,
        }
    }

    fn cose(&self) -> Vec<u8> {
        let p = self.key.verifying_key().to_sec1_point(false);
        let mut v = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        v.extend_from_slice(p.x().unwrap());
        v.extend_from_slice(&[0x22, 0x58, 0x20]);
        v.extend_from_slice(p.y().unwrap());
        v
    }

    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        json!({ "type": kind, "challenge": B64.encode(challenge), "origin": origin, "crossOrigin": false })
            .to_string()
            .into_bytes()
    }

    fn register(&self, rp_id: &str, origin: &str, challenge: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(0x01 | 0x40 | 0x04);
        ad.extend_from_slice(&self.count.to_be_bytes());
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        ad.extend_from_slice(&self.id);
        ad.extend_from_slice(&self.cose());
        let mut obj = vec![0xa3, 0x63];
        obj.extend_from_slice(b"fmt");
        obj.push(0x64);
        obj.extend_from_slice(b"none");
        obj.push(0x67);
        obj.extend_from_slice(b"attStmt");
        obj.push(0xa0);
        obj.push(0x68);
        obj.extend_from_slice(b"authData");
        obj.extend_from_slice(&cbor_bytes(&ad));
        (Self::client_data("webauthn.create", challenge, origin), obj)
    }

    fn assert(
        &mut self,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.count += 1;
        let cdj = Self::client_data("webauthn.get", challenge, origin);
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(0x01 | 0x04);
        ad.extend_from_slice(&self.count.to_be_bytes());
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cdj));
        let sig: Signature = self.key.sign(&msg);
        (cdj, ad, sig.to_der().as_bytes().to_vec())
    }
}

async fn a_passkey_ceremony_begins_and_finishes_in_its_organisation(backend: Backend) {
    let w = World::start(backend, false, None).await;
    let (a, _b) = both_set_up(&w).await;
    let b_before = w.b.snapshot();
    let mut key = Authn::new();
    let (host, origin) = (w.a.host, w.a.public_url.clone());

    // Registration: begin (a challenge row in A) ...
    let c = w.a.bearer(&a.access);
    let o = c
        .post_json("/v1/me/passkeys/options", &json!({}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        o["public_key"]["rp"]["id"], host,
        "the relying party is A's host"
    );
    assert_eq!(w.a.snapshot().challenges, 1, "the challenge is a row of A");
    assert_eq!(w.b.snapshot().challenges, 0);
    // ... and finish.
    let (cdj, att) = key.register(host, &origin, &dec(&o, "challenge"));
    c.post_json(
        "/v1/me/passkeys",
        &json!({
            "id": B64.encode(&key.id),
            "client_data_json": B64.encode(cdj),
            "attestation_object": B64.encode(att),
            "name": "laptop",
        }),
    )
    .await
    .expect(201);
    assert_eq!(w.a.snapshot().passkeys, 1);
    assert_eq!(w.a.snapshot().challenges, 0, "the challenge was spent");
    assert_eq!(w.b.snapshot().passkeys, 0);

    // Sign-in: begin on A ...
    let req = auth_req();
    let mut br = w.a.browser();
    let p = br.get(&authorize_path(&req)).await;
    let csrf = p.csrf();
    let post = |br: &Browser, path: &'static str, body: Value| {
        let mut rb =
            w.a.http
                .post(format!("{}{path}", w.a.base))
                .header("x-csrf-token", csrf.clone())
                .json(&body);
        if let Some(c) = &br.cookie {
            rb = rb.header("cookie", format!("parla_sid={c}"));
        }
        async move {
            let r = rb.send().await.unwrap();
            let status = r.status().as_u16();
            (status, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let (st, o) = post(&br, "/webauthn/options", json!({})).await;
    assert_eq!(st, 200, "{o}");
    assert_eq!(w.a.snapshot().challenges, 1);
    assert_eq!(w.b.snapshot().challenges, 0);
    // ... the same answer on B's host is refused (no such challenge or key) ...
    let parts = key.assert(host, &origin, &dec(&o, "challenge"));
    let body = json!({
        "id": B64.encode(&key.id),
        "client_data_json": B64.encode(&parts.0),
        "authenticator_data": B64.encode(&parts.1),
        "signature": B64.encode(&parts.2),
        "user_handle": null,
    });
    let on_b =
        w.b.http
            .post(format!("{}/webauthn/assert", w.b.base))
            .header("x-csrf-token", csrf.clone())
            .json(&body)
            .send()
            .await
            .unwrap();
    assert_ne!(on_b.status().as_u16(), 200, "B accepted A's passkey");
    assert_eq!(w.a.snapshot().challenges, 1, "A's challenge stands");
    // ... and finishes on A.
    let (st, j) = post(&br, "/webauthn/assert", body).await;
    assert_eq!(st, 200, "{j}");
    assert!(j["redirect"].is_string());
    assert_eq!(w.a.snapshot().challenges, 0);
    let row = w.a.sql().passkeys_of(&w.a.user_id()).unwrap();
    assert_eq!(row[0].sign_count, 1);

    let b_after = w.b.snapshot();
    assert_eq!(b_after.passkeys, b_before.passkeys);
    assert_eq!(b_after.challenges, b_before.challenges);
    assert_eq!(b_after.devices, b_before.devices);
    assert_eq!(b_after.password, b_before.password);
}

// ---------------------------------------------------------- reset and mail

async fn a_reset_link_leads_back_to_the_organisation_that_mailed_it(backend: Backend) {
    // No scheduler yet: the mail waits in the job table of its organisation.
    let w = World::start(backend, false, None).await;
    let _ = both_set_up(&w).await;
    let b_before = w.b.snapshot();
    let mut br = w.a.browser();
    let p = br.get("/reset").await;
    assert_eq!(p.status, 200, "{}", p.body);
    let sent = br
        .post("/reset", &[("csrf", &p.csrf()), ("email", EMAIL_A)])
        .await;
    assert_eq!(sent.status, 200);
    // The queued message is a row of A, not of B.
    let queued = tokio::time::timeout(Duration::from_secs(5), async {
        while w.a.snapshot().mail_jobs == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(queued.is_ok(), "the mail was queued in A");
    assert_eq!(w.b.snapshot().mail_jobs, 0, "nothing queued in B");
    // The scheduler delivers A's job (it finds it through the resolver).
    w.state.start_background();
    let got = w.smtp.wait_for(1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].to, vec![EMAIL_A.to_owned()]);
    let link = link_in(&got[0].body, "/reset/");
    assert!(
        link.starts_with(&format!("{}/reset/", w.a.public_url)),
        "the link points at A's host: {link}"
    );
    let path = link.strip_prefix(&w.a.public_url).unwrap().to_owned();
    // The token belongs to A: B's form does not accept it, and B's owner
    // keeps their password.
    let mut onb = w.b.browser();
    let p = onb.get(&path).await;
    let tried = onb
        .post(
            &path,
            &[("csrf", &p.csrf()), ("password", "a hijacking passphrase")],
        )
        .await;
    assert_ne!(tried.status, 303, "{}", tried.body);
    assert_eq!(w.b.snapshot().password, b_before.password);
    assert!(
        login(&w.b, "alice", "a hijacking passphrase")
            .await
            .is_err()
    );
    let p = br.get(&path).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let done = br
        .post(
            &path,
            &[("csrf", &p.csrf()), ("password", "a brand new passphrase")],
        )
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(login(&w.a, "alice", "a brand new passphrase").await.is_ok());
    assert!(login(&w.a, "alice", PW_A).await.is_err());
    // B's owner is untouched: same password hash, still signs in with its own.
    let b_after = w.b.snapshot();
    assert_eq!(b_after.password, b_before.password);
    assert_eq!(b_after.users, b_before.users);
    assert!(login(&w.b, "alice", PW_B).await.is_ok());
    // B's address on B's host mails a link to B's host.
    let mut bb = w.b.browser();
    let p = bb.get("/reset").await;
    bb.post("/reset", &[("csrf", &p.csrf()), ("email", EMAIL_B)])
        .await;
    let got = w.smtp.wait_for(2).await;
    assert_eq!(got.len(), 2);
    let link_b = link_in(&got[1].body, "/reset/");
    assert!(
        link_b.starts_with(&format!("{}/reset/", w.b.public_url)),
        "{link_b}"
    );
}

// ------------------------------------------------------------------ jobs

/// A schedule that names the organisation of the next job (and says any job
/// is due at once).
struct Names {
    next: Mutex<Option<String>>,
    wake: Arc<Notify>,
}

impl JobSchedule for Names {
    fn notice(&self, _org: &str, _due_us: u64) {}
    fn next_due<'a>(
        &'a self,
        _class: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>> {
        Box::pin(async move { Ok(self.next.lock().unwrap().clone().map(|o| (o, 1))) })
    }
    fn waker(&self, _class: &str) -> Arc<Notify> {
        self.wake.clone()
    }
}

async fn until(mut ok: impl FnMut() -> bool) -> bool {
    for _ in 0..400 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    ok()
}

async fn a_job_runs_against_the_organisation_the_schedule_names(backend: Backend) {
    let sched = Arc::new(Names {
        next: Mutex::new(None),
        wake: Arc::new(Notify::new()),
    });
    let w = World::start(backend, true, Some(sched.clone())).await;
    // The housekeeping jobs are seeded in every organisation served.
    assert!(
        until(|| {
            w.a.sql().jobs_of_kind("hk_events").unwrap() == 1
                && w.b.sql().jobs_of_kind("hk_events").unwrap() == 1
        })
        .await,
        "housekeeping seeded per organisation"
    );
    // One mail job in each organisation's job table.
    let job = |to: &str| json!({ "to": to, "subject": "Queued", "body": format!("job for {to}") });
    w.a.sql()
        .enqueue_job("mail_send", 1, &job(EMAIL_A), None)
        .unwrap();
    w.b.sql()
        .enqueue_job("mail_send", 1, &job(EMAIL_B), None)
        .unwrap();
    // The schedule names B: B's job runs, against B's storage; A's waits.
    *sched.next.lock().unwrap() = Some(w.b.org_id.clone());
    sched.wake.notify_waiters();
    let ran = until(|| {
        sched.wake.notify_waiters();
        w.b.sql().jobs_of_kind("mail_send").unwrap() == 0
    })
    .await;
    assert!(ran, "B's job did not run");
    assert_eq!(
        w.a.sql().jobs_of_kind("mail_send").unwrap(),
        1,
        "A's job waits"
    );
    let got = w.smtp.wait_for(1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].to, vec![EMAIL_B.to_owned()]);
    // Then A.
    *sched.next.lock().unwrap() = Some(w.a.org_id.clone());
    let ran = until(|| {
        sched.wake.notify_waiters();
        w.a.sql().jobs_of_kind("mail_send").unwrap() == 0
    })
    .await;
    assert!(ran, "A's job did not run");
    let got = w.smtp.wait_for(2).await;
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].to, vec![EMAIL_A.to_owned()]);
}

// ------------------------------------------------------- both back ends

macro_rules! on_both {
    ($($name:ident),+ $(,)?) => {$(
        mod $name {
            use super::*;
            #[tokio::test]
            async fn sqlite() {
                super::$name(Backend::Sqlite).await;
            }
            #[tokio::test]
            async fn postgres() {
                if !common::pg::available() {
                    return;
                }
                super::$name(Backend::Postgres).await;
            }
        }
    )+};
}

// ------------------------------------------- setup tokens, turns, limits and public hosts

/// The configured setup token belongs to the default organisation; here the
/// resolver has none, so both organisations get generated tokens.
async fn the_configured_setup_token_claims_no_other_organisation(backend: Backend) {
    let configured = "configured-".to_owned() + &"s".repeat(20);
    let c2 = configured.clone();
    let w = World::start_tweaked(backend, true, None, move |cfg| {
        cfg.auth.setup_token = Some(c2);
    })
    .await;
    let (ta, tb) = (w.setup_token(&w.a).await, w.setup_token(&w.b).await);
    assert_ne!(ta, configured);
    assert_ne!(tb, configured);
    assert_ne!(ta, tb);
}

/// At start the server stores an organisation's token and then prints it. The
/// setup page can answer in between: it shows as soon as the token is stored.
async fn the_setup_page_can_answer_before_the_token_is_printed(backend: Backend) {
    let w = World::start(backend, false, None).await;
    let stored = Arc::new(Notify::new());
    // Held until `hold` is dropped, by a failing test too.
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let (console, at, held) = (w.console.clone(), stored.clone(), Mutex::new(held));
    w.state.auth.set_console(move |l| {
        // The start-up task stops here, with the token stored.
        at.notify_one();
        tokio::task::block_in_place(|| {
            let _ = held.lock().unwrap().recv();
        });
        console.send_modify(|v| v.push(l.to_owned()));
    });
    w.state.start_background();
    stored.notified().await;
    let p = w.a.browser().get("/setup").await;
    assert_eq!(p.status, 200, "{}", p.body);
    assert_eq!(*w.console.borrow(), Vec::<String>::new());
    // The printing goes on only once the test looks for the token.
    let (token, ()) = tokio::join!(w.setup_token(&w.a), async move { drop(hold) });
    assert_eq!(w.a.snapshot().setup_token, Some(token));
}

mod the_setup_page_can_answer_before_the_token_is_printed {
    use super::*;
    // The held line blocks a worker thread, so there is more than one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sqlite() {
        super::the_setup_page_can_answer_before_the_token_is_printed(Backend::Sqlite).await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn postgres() {
        if !common::pg::available() {
            return;
        }
        super::the_setup_page_can_answer_before_the_token_is_printed(Backend::Postgres).await;
    }
}

/// Ready organisations take turns, and a notice for one kind of job wakes
/// only its class.
async fn ready_organisations_take_turns_and_a_notice_wakes_one_class(backend: Backend) {
    use futures_util::FutureExt;
    use server_http::services::jobs::LocalSchedule;
    let w = World::start(backend, false, None).await;
    let sched = LocalSchedule::new(w.state.resolver.clone(), Arc::new(SystemClock));
    let job = |to: &str| json!({ "to": to, "subject": "Queued", "body": "x" });
    // A has a backlog due long ago; B has one job due a little later.
    for n in 0..3 {
        w.a.sql()
            .enqueue_job("mail_send", 1, &job(&format!("a{n}@example.com")), None)
            .unwrap();
    }
    w.b.sql()
        .enqueue_job("mail_send", 2, &job(EMAIL_B), None)
        .unwrap();
    let mut order = vec![];
    for _ in 0..4 {
        let (org, _) = sched
            .next_due("delivery")
            .await
            .unwrap()
            .expect("a job is due");
        order.push(org);
    }
    assert!(
        order[..2].contains(&w.a.org_id) && order[..2].contains(&w.b.org_id),
        "B waited behind A's backlog: {order:?}"
    );
    // Only the class of the kind is woken.
    while sched.waker("delivery").notified().now_or_never().is_some() {}
    while sched.waker("text").notified().now_or_never().is_some() {}
    sched.notice_kind(&w.a.org_id, "mail_send", 5);
    assert!(sched.waker("delivery").notified().now_or_never().is_some());
    assert!(sched.waker("text").notified().now_or_never().is_none());
}

/// One organisation cannot take every password hashing place.
async fn one_organisation_cannot_take_every_password_admission(backend: Backend) {
    let w = World::start(backend, false, None).await;
    let mut held = vec![];
    while let Some(p) = w.state.auth.admit_password_request(Some(&w.a.org_id)) {
        held.push(p);
        assert!(held.len() < 1000);
    }
    assert!(
        w.state
            .auth
            .admit_password_request(Some(&w.b.org_id))
            .is_some(),
        "A took every place ({} held)",
        held.len()
    );
}

/// Every organisation's host is the server's own, by one rule.
async fn every_organisations_public_host_is_the_servers_own(backend: Backend) {
    let w = World::start(backend, false, None).await;
    let hosts = server_http::previews::fetch::own_hosts("http://127.0.0.1:1", &*w.state.resolver);
    for h in [w.a.host, w.b.host] {
        assert!(hosts.iter().any(|x| x == h), "{h} is not own: {hosts:?}");
    }
}

on_both!(
    the_configured_setup_token_claims_no_other_organisation,
    ready_organisations_take_turns_and_a_notice_wakes_one_class,
    one_organisation_cannot_take_every_password_admission,
    every_organisations_public_host_is_the_servers_own,
);

/// One organisation whose storage fails does not stall the others.
#[tokio::test]
async fn a_failing_organisation_does_not_stall_the_jobs_of_the_others() {
    if common::pg::sqlite_only("it breaks the SQLite file of one organisation") {
        return;
    }
    let w = World::start(Backend::Sqlite, false, None).await;
    // Organisation B loses its job table.
    let b_db = w._dirs[1].path().join("org.db");
    rusqlite::Connection::open(b_db)
        .unwrap()
        .execute_batch("ALTER TABLE jobs RENAME TO jobs_gone")
        .unwrap();
    w.state.start_background();
    // A's housekeeping is seeded and A's mail still goes out.
    assert!(
        until(|| w.a.sql().jobs_of_kind("hk_events").unwrap() == 1).await,
        "A was not seeded"
    );
    w.a.sql()
        .enqueue_job(
            "mail_send",
            1,
            &json!({ "to": EMAIL_A, "subject": "Queued", "body": "from A" }),
            None,
        )
        .unwrap();
    w.state.jobs.wake_org(&w.a.org_id);
    let got = w.smtp.wait_for(1).await;
    assert_eq!(got[0].to, vec![EMAIL_A.to_owned()]);
}

on_both!(
    setup_is_per_organisation,
    password_sign_in_and_tokens_stay_in_their_organisation,
    a_lockout_on_one_organisation_does_not_lock_the_other,
    an_email_code_is_issued_and_spent_in_its_organisation,
    a_passkey_ceremony_begins_and_finishes_in_its_organisation,
    a_reset_link_leads_back_to_the_organisation_that_mailed_it,
    a_job_runs_against_the_organisation_the_schedule_names,
);

/// One address using up a limit on A is not refused on B, and A stays limited.
/// The limiter is memory only, so the back end changes nothing here.
async fn an_address_limited_on_one_organisation_is_not_limited_on_the_other(backend: Backend) {
    // A tier that practically never refills, so wall-clock time cannot matter.
    let w = World::start_tweaked(backend, false, None, |cfg| {
        cfg.rate_limits.read = server_http::ratelimit::Tier::new(3, 0.0001);
        cfg.rate_limits.address_factor = 1;
    })
    .await;
    let get = |site: &Site| {
        let url = format!("{}/.well-known/parla", site.base);
        let http = site.http.clone();
        async move { http.get(url).send().await.unwrap().status().as_u16() }
    };
    for n in 0..3 {
        assert_eq!(get(&w.a).await, 200, "request {n} on A");
    }
    assert_eq!(get(&w.a).await, 429, "A refuses the fourth");
    assert_eq!(get(&w.b).await, 200, "the same address still passes on B");
    assert_eq!(get(&w.a).await, 429, "A stays limited");
}

/// The small per-feature buckets (here the public file link lookups, 120 per
/// address) are per organisation too.
async fn a_feature_limit_used_up_on_one_organisation_is_not_used_up_on_the_other(backend: Backend) {
    let w = World::start(backend, false, None).await;
    let get = |site: &Site| {
        let url = format!("{}/public/files/{}", site.base, "x".repeat(8));
        let http = site.http.clone();
        async move { http.get(url).send().await.unwrap().status().as_u16() }
    };
    let mut limited = false;
    for _ in 0..400 {
        match get(&w.a).await {
            404 => {}
            429 => {
                limited = true;
                break;
            }
            other => panic!("unexpected {other}"),
        }
    }
    assert!(limited, "A reaches its limit");
    // This bucket refills two a second, so "A stays limited" would depend on
    // the clock; the test above pins it with a tier that never refills.
    assert_eq!(get(&w.b).await, 404, "the same address still passes on B");
}

on_both!(a_feature_limit_used_up_on_one_organisation_is_not_used_up_on_the_other);

on_both!(an_address_limited_on_one_organisation_is_not_limited_on_the_other);

/// A job enqueued (and noticed) while the schedule is reading an
/// organisation's next-due must still be found by the next look.
async fn a_notice_during_a_read_is_not_lost(backend: Backend) {
    use server_http::services::jobs::LocalSchedule;
    let w = World::start(backend, false, None).await;
    let sched = Arc::new(LocalSchedule::new(
        w.state.resolver.clone(),
        Arc::new(SystemClock),
    ));
    // The first read finds nothing; the job arrives right after it.
    let (storage, org) = (w.a.storage.clone(), w.a.org_id.clone());
    let s2 = sched.clone();
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    sched.set_after_read(Arc::new(move |id| {
        if id == org && !fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            sql(&*storage)
                .enqueue_job(
                    "mail_send",
                    1,
                    &json!({ "to": EMAIL_A, "subject": "Queued", "body": "x" }),
                    None,
                )
                .unwrap();
            s2.notice(id, 1);
        }
    }));
    let _ = sched.next_due("delivery").await.unwrap();
    let got = sched.next_due("delivery").await.unwrap();
    assert_eq!(
        got.map(|(o, _)| o),
        Some(w.a.org_id.clone()),
        "the notice was lost"
    );
}

on_both!(a_notice_during_a_read_is_not_lost);

// ------------------------------------------- wake-ups, back-off and hosts

/// A schedule that records which organisations were told of a job.
struct Recorder {
    seen: Mutex<Vec<String>>,
    wake: Arc<Notify>,
}

impl JobSchedule for Recorder {
    fn notice(&self, org: &str, _due_us: u64) {
        self.seen.lock().unwrap().push(org.to_owned());
    }
    fn next_due<'a>(
        &'a self,
        _class: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>> {
        Box::pin(async { Ok(None) })
    }
    fn waker(&self, _class: &str) -> Arc<Notify> {
        self.wake.clone()
    }
}

fn nothing() -> server_http::store::Committed<()> {
    server_http::store::Committed {
        value: (),
        events: vec![],
        replayed: false,
        job_armed: false,
        ended_access: vec![],
        audience: vec![],
        actions: vec![],
    }
}

/// A job armed by a commit in A wakes A even when a commit in B finishes
/// between A's write and A's wake.
async fn a_job_armed_in_one_organisation_wakes_that_organisation(backend: Backend) {
    let rec = Arc::new(Recorder {
        seen: Mutex::new(vec![]),
        wake: Arc::new(Notify::new()),
    });
    let w = World::start(backend, false, Some(rec.clone())).await;
    let ctx = |s: &Site| OrgContext {
        org_id: s.org_id.clone(),
        storage: s.storage.clone(),
    };
    let (ca, cb) = (ctx(&w.a), ctx(&w.b));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let st = w.state.clone();
    let a = tokio::spawn(async move {
        st.commit(&ca, move |s| {
            let c = server_http::store::sql(s).queue_probe_job("probe:a")?;
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            Ok(c)
        })
        .await
        .unwrap();
    });
    entered_rx.await.unwrap();
    // B commits completely while A's write waits.
    w.state.commit(&cb, |_s| Ok(nothing())).await.unwrap();
    release_tx.send(()).unwrap();
    a.await.unwrap();
    let seen = rec.seen.lock().unwrap().clone();
    assert!(
        seen.contains(&w.a.org_id),
        "A's armed job was not announced: {seen:?}"
    );
    assert!(
        !seen.contains(&w.b.org_id),
        "B armed nothing but was announced: {seen:?}"
    );
}

on_both!(a_job_armed_in_one_organisation_wakes_that_organisation);

/// An organisation that is backing off is not named as the next one to run:
/// the class waits for its retry instead of looping once a second.
#[tokio::test]
async fn a_backing_off_organisation_is_not_the_next_due() {
    use server_http::services::jobs::LocalSchedule;
    if common::pg::sqlite_only("it breaks the SQLite file of one organisation") {
        return;
    }
    let w = World::start(Backend::Sqlite, false, None).await;
    let sched = LocalSchedule::new(w.state.resolver.clone(), Arc::new(SystemClock));
    sched.set_retry(Duration::from_secs(600), Duration::from_secs(600));
    w.a.sql()
        .enqueue_job(
            "mail_send",
            1,
            &json!({ "to": EMAIL_A, "subject": "Queued", "body": "x" }),
            None,
        )
        .unwrap();
    let first = sched.next_due("delivery").await.unwrap();
    assert_eq!(first.map(|(o, _)| o), Some(w.a.org_id.clone()));
    // A loses its job table; the pick made A stale, so it is read again.
    rusqlite::Connection::open(w._dirs[0].path().join("org.db"))
        .unwrap()
        .execute_batch("ALTER TABLE jobs RENAME TO jobs_gone")
        .unwrap();
    let again = sched.next_due("delivery").await.unwrap();
    assert_eq!(again, None, "a backing-off organisation was named");
}

/// The share of password places an organisation may take follows the number
/// of organisations served now, not the number when it was first seen.
async fn the_password_share_follows_the_live_organisation_count(backend: Backend) {
    let w = World::start(backend, false, None).await;
    // Only A is served when it is first seen: it gets every place.
    w.resolver
        .visible
        .store(1, std::sync::atomic::Ordering::SeqCst);
    drop(w.state.auth.admit_password_request(Some(&w.a.org_id)));
    // B joins; A may no longer take what B needs.
    w.resolver
        .visible
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let mut held = vec![];
    while let Some(p) = w.state.auth.admit_password_request(Some(&w.a.org_id)) {
        held.push(p);
        assert!(held.len() < 1000);
    }
    assert!(
        w.state
            .auth
            .admit_password_request(Some(&w.b.org_id))
            .is_some(),
        "A kept its single-organisation share ({} held)",
        held.len()
    );
}

on_both!(the_password_share_follows_the_live_organisation_count);

/// Organisations on one host whose paths nest would share a cookie: the
/// resolver is refused at start.
#[tokio::test]
async fn organisations_on_one_host_with_nested_paths_are_refused() {
    let mut dirs = vec![];
    let mut pg = vec![];
    for (urls, ok) in [
        (
            ["https://h.example.test", "https://h.example.test/acme"],
            false,
        ),
        (
            ["https://h.example.test/a", "https://h.example.test/a/b"],
            false,
        ),
        // Cookies ignore ports: another port is the same cookie jar.
        (
            ["https://h.example.test:8443", "https://h.example.test/acme"],
            false,
        ),
        (
            [
                "https://h.example.test:8443/a",
                "https://h.example.test:9443/a/b",
            ],
            false,
        ),
        (
            [
                "https://h.example.test:8443/a",
                "https://h.example.test:9443/b",
            ],
            true,
        ),
        (
            ["https://h.example.test/a", "https://h.example.test/b"],
            true,
        ),
        (
            ["https://h.example.test", "https://i.example.test/acme"],
            true,
        ),
    ] {
        let entries: Vec<Entry> = urls
            .iter()
            .enumerate()
            .map(|(i, u)| {
                let storage = open_storage(Backend::Sqlite, &mut dirs, &mut pg);
                let org = storage.create_org(&format!("Org {i}")).unwrap();
                Entry {
                    host: "h.example.test",
                    public_url: (*u).to_owned(),
                    ctx: OrgContext {
                        org_id: org.id,
                        storage,
                    },
                }
            })
            .collect();
        let visible = std::sync::atomic::AtomicUsize::new(entries.len());
        let resolver = Arc::new(HostResolver {
            orgs: entries,
            visible,
        });
        let data = tempfile::tempdir().unwrap();
        let cfg = Config::new("http://127.0.0.1:1", data.path());
        let clock: Arc<dyn server_http::store::Clock> = Arc::new(SystemClock);
        let built = Server::builder(cfg)
            .org_resolver(resolver.clone())
            .token_validator(Arc::new(Validator::per_org(resolver, clock, true)))
            .build();
        match (built, ok) {
            (Ok(_), true) | (Err(_), false) => {}
            (Ok(_), false) => panic!("{urls:?} were accepted"),
            (Err(e), true) => panic!("{urls:?} were refused: {e}"),
        }
    }
}

#[tokio::test]
async fn an_action_record_names_the_organisation_it_belongs_to() {
    use parla_server_ext::{Actor, NewAction};
    let w = World::start(Backend::Sqlite, false, None).await;
    let log = w.watcher.log();
    for site in [&w.a, &w.b] {
        let a = NewAction::new(
            "ext.demo.done",
            Actor::Operator,
            "thing",
            site.org_id.clone(),
        );
        log.record(&site.org_id, a).await.unwrap();
    }
    for site in [&w.a, &w.b] {
        let page = log.read(&site.org_id, None, 10).await.unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].org, site.org_id);
        assert_eq!(page.records[0].action.target.id, site.org_id);
    }
}

/// The own-host list is worked out again only when the resolver's list of
/// organisations changes.
#[tokio::test]
async fn the_own_hosts_are_cached_until_the_organisation_list_changes() {
    struct Counting {
        inner: Arc<HostResolver>,
        urls: std::sync::atomic::AtomicUsize,
    }
    impl OrgResolver<dyn Storage> for Counting {
        fn resolve(&self, h: Option<&str>, p: &str) -> Option<OrgContext<dyn Storage>> {
            self.inner.resolve(h, p)
        }
        fn resolve_id(&self, id: &str) -> Option<OrgContext<dyn Storage>> {
            self.inner.resolve_id(id)
        }
        fn org_ids(&self) -> Vec<String> {
            self.inner.org_ids()
        }
        fn public_url(&self, id: &str) -> Option<String> {
            self.urls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.public_url(id)
        }
    }
    let w = World::start(Backend::Sqlite, false, None).await;
    let c = Arc::new(Counting {
        inner: w.resolver.clone(),
        urls: std::sync::atomic::AtomicUsize::new(0),
    });
    let own =
        server_http::previews::fetch::OwnHosts::cached("http://127.0.0.1:1".into(), c.clone());
    let first = own.get();
    let n = c.urls.load(std::sync::atomic::Ordering::SeqCst);
    for _ in 0..5 {
        assert_eq!(own.get(), first);
    }
    assert_eq!(
        c.urls.load(std::sync::atomic::Ordering::SeqCst),
        n,
        "recomputed"
    );
    w.resolver
        .visible
        .store(1, std::sync::atomic::Ordering::SeqCst);
    assert!(own.get().len() < first.len(), "a changed list is picked up");
}

#[tokio::test]
async fn a_single_storage_validator_answers_for_its_organisation_only() {
    use parla_server_ext::{AuthError, TokenValidator};
    use server_http::auth::Validator;
    use server_http::orgs::DevTokens;
    let srv = TestServer::start().await;
    let st = srv.storage();
    let a = srv.client("alice").await;
    let (pat, body) =
        common::adm::pat_client(&srv, &a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let _ = pat;
    let token = body["token"].as_str().unwrap().to_owned();
    let dev = DevTokens::new(&[("tok-x".to_owned(), "alice".to_owned())], "chat", &*st)
        .unwrap()
        .for_org("org_one");
    let v = Validator::new(
        "org_one",
        st.clone(),
        std::sync::Arc::new(server_http::store::SystemClock),
        Some(dev),
        true,
    );
    assert!(v.validate("org_one", "tok-x").await.is_ok());
    assert!(v.validate("org_one", &token).await.is_ok());
    assert_eq!(
        v.validate("org_two", "tok-x").await.err(),
        Some(AuthError::Invalid)
    );
    assert_eq!(
        v.validate("org_two", &token).await.err(),
        Some(AuthError::Invalid)
    );
}

struct Phantom;

impl parla_server_ext::TokenValidator for Phantom {
    fn validate<'a>(
        &'a self,
        _org: &'a str,
        _bearer: &'a str,
    ) -> parla_server_ext::BoxFuture<
        'a,
        Result<parla_server_ext::Principal, parla_server_ext::AuthError>,
    > {
        Box::pin(async {
            Ok(parla_server_ext::Principal {
                user_id: "u_ghost".into(),
                device_id: "dev_ghost".into(),
                scope: "chat admin".into(),
                expires_us: None,
            })
        })
    }

    fn describe(&self) -> parla_server_ext::AuthDescription {
        parla_server_ext::AuthDescription::default()
    }
}

#[tokio::test]
async fn a_principal_without_a_user_row_is_not_accepted() {
    let srv =
        TestServer::start_built(|_| {}, |b| b.token_validator(std::sync::Arc::new(Phantom))).await;
    Client::raw(&srv.base, "anything")
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[test]
fn buckets_are_per_organisation_and_the_address_is_checked_first() {
    use server_http::ratelimit::{Class, RateLimiter, RateLimits, Tier};
    let cfg = RateLimits {
        read: Tier::new(2, 0.0),
        address_factor: 2,
        ..RateLimits::default()
    };
    let lim = RateLimiter::new(cfg, "");
    let now = 1_000_000;
    let go = |org: &str, cred: &str, addr: &str| {
        lim.check(Class::Read, org, Some(cred), addr, None, now)
    };
    // The same token and address in two organisations: separate buckets.
    go("o_a", "tok", "10.0.0.1").unwrap();
    go("o_a", "tok", "10.0.0.1").unwrap();
    assert!(go("o_a", "tok", "10.0.0.1").is_err());
    go("o_b", "tok", "10.0.0.1").unwrap();
    // One address making up tokens cannot grow the table past its own limit.
    let before = lim.len();
    for n in 0..40 {
        let _ = go("o_c", &format!("made-up-{n}"), "10.0.0.9");
    }
    assert!(lim.len() <= before + 1 + 4, "{} buckets", lim.len());
}

struct Listing {
    a: parla_server_ext::OrgContext<dyn server_http::store::Storage>,
    b: parla_server_ext::OrgContext<dyn server_http::store::Storage>,
}

impl parla_server_ext::OrgResolver<dyn server_http::store::Storage> for Listing {
    fn resolve(
        &self,
        host: Option<&str>,
        _path: &str,
    ) -> Option<parla_server_ext::OrgContext<dyn server_http::store::Storage>> {
        match host {
            Some("a.example.test") => Some(self.a.clone()),
            Some("b.example.test") => Some(self.b.clone()),
            _ => None,
        }
    }
    fn org_ids(&self) -> Vec<String> {
        vec![self.a.org_id.clone(), self.b.org_id.clone()]
    }
}

fn org_ctx(
    dir: &tempfile::TempDir,
    name: &str,
) -> parla_server_ext::OrgContext<dyn server_http::store::Storage> {
    let s = server_http::store::SqliteStorage::open(
        dir.path().join(format!("{name}.db")),
        server_http::store::OpenOptions::default(),
    )
    .unwrap();
    let org = server_http::store::Storage::create_org(&s, name).unwrap();
    parla_server_ext::OrgContext {
        org_id: org.id,
        storage: std::sync::Arc::new(s),
    }
}

#[test]
fn a_resolver_whose_answers_disagree_is_refused_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let r = Listing {
        a: org_ctx(&dir, "a"),
        b: org_ctx(&dir, "b"),
    };
    let data = tempfile::tempdir().unwrap();
    let cfg = server_http::Config::new("http://127.0.0.1:1", data.path());
    let err = match server_http::Server::builder(cfg)
        .org_resolver(std::sync::Arc::new(r))
        .token_validator(std::sync::Arc::new(Phantom))
        .build()
    {
        Ok(_) => panic!("started with a resolver that does not know its own ids"),
        Err(e) => e,
    };
    assert!(err.contains("resolve_id"), "{err}");
}

/// A resolver that knows its ids but gives the public URLs it is told to.
struct Urls {
    inner: Listing,
    urls: [Option<&'static str>; 2],
}

impl parla_server_ext::OrgResolver<dyn server_http::store::Storage> for Urls {
    fn resolve(
        &self,
        host: Option<&str>,
        path: &str,
    ) -> Option<parla_server_ext::OrgContext<dyn server_http::store::Storage>> {
        self.inner.resolve(host, path)
    }
    fn resolve_id(
        &self,
        id: &str,
    ) -> Option<parla_server_ext::OrgContext<dyn server_http::store::Storage>> {
        [&self.inner.a, &self.inner.b]
            .into_iter()
            .find(|c| c.org_id == id)
            .cloned()
    }
    fn org_ids(&self) -> Vec<String> {
        self.inner.org_ids()
    }
    fn public_url(&self, id: &str) -> Option<String> {
        let i = usize::from(id == self.inner.b.org_id);
        self.urls[i].map(str::to_owned)
    }
}

#[test]
fn public_urls_must_be_given_and_distinct() {
    for (urls, needle) in [
        ([Some("https://a.example.test"), None], "public_url"),
        (
            [
                Some("https://a.example.test"),
                Some("https://a.example.test/"),
            ],
            "share the public URL",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let r = Urls {
            inner: Listing {
                a: org_ctx(&dir, "a"),
                b: org_ctx(&dir, "b"),
            },
            urls,
        };
        let data = tempfile::tempdir().unwrap();
        let cfg = server_http::Config::new("http://127.0.0.1:1", data.path());
        let err = match server_http::Server::builder(cfg)
            .org_resolver(std::sync::Arc::new(r))
            .token_validator(std::sync::Arc::new(Phantom))
            .build()
        {
            Ok(_) => panic!("started with urls {urls:?}"),
            Err(e) => e,
        };
        assert!(err.contains(needle), "{err}");
    }
}

#[tokio::test]
async fn an_external_resolver_gets_setup_for_its_default_organisation() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = org_ctx(&dir, "solo");
    let data = tempfile::tempdir().unwrap();
    let mut cfg = server_http::Config::new("http://127.0.0.1:1", data.path());
    cfg.seed_demo = false;
    let server = server_http::Server::builder(cfg)
        .org_resolver(std::sync::Arc::new(server_http::orgs::SingleOrg::new(
            ctx.org_id.clone(),
            ctx.storage.clone(),
        )))
        .token_validator(std::sync::Arc::new(Phantom))
        .build()
        .expect("build");
    assert!(server.state().auth.in_org(&ctx).setup_open().await);
}

#[test]
fn the_cookie_path_follows_the_organisations_own_url() {
    use server_http::http::cookie_path_of;
    assert_eq!(cookie_path_of("https://chat.example.test"), "/");
    assert_eq!(cookie_path_of("https://chat.example.test/"), "/");
    assert_eq!(cookie_path_of("https://chat.example.test/acme/"), "/acme");
    assert_eq!(cookie_path_of("https://chat.example.test/b?x=1#y"), "/b");
}

#[tokio::test]
async fn the_settled_set_forgets_the_least_recently_used() {
    let srv = TestServer::start().await;
    let auth = &srv.state.auth;
    auth.set_settled_max(3);
    for id in ["o1", "o2", "o3"] {
        auth.settled_insert(id);
    }
    assert!(auth.settled_contains("o1")); // o1 is now the freshest
    auth.settled_insert("o4"); // evicts o2, not everything
    assert!(auth.settled_contains("o1"));
    assert!(auth.settled_contains("o3"));
    assert!(auth.settled_contains("o4"));
    assert!(!auth.settled_contains("o2"));
}
