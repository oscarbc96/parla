//! Sign-in: the OAuth issuer, passwords, one-time codes,
//! invites, throttling, the mail seam and the token validator.
//!
//! Secrets never reach the log: `Auth::log` takes an event name and
//! identifier pairs only, and storage holds SHA-256 hashes.

pub mod cbor;
pub mod mail;
pub mod oauth;
pub mod oidc;
pub mod passkey;
pub mod password;
pub mod smtp;
pub mod templates;
pub mod throttle;
pub mod totp;
pub mod user_token;
pub mod validator;

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use parla_server_ext::{KeyProvider, NewAction, OrgContext, OrgResolver};

use tokio::sync::watch;

use crate::actions::{Observers, deliver};
use crate::store::Clock;
pub use mail::{CapturingMailer, Mail, Mailer, NoopMailer};
pub use password::ArgonParams;
pub use server_base::auth::{pat, scopes, tokens};
pub use throttle::{Denied, Throttle, ThrottleConfig};
pub use validator::Validator;

const SEC: u64 = 1_000_000;

/// Settings of the sign-in machinery.
#[derive(Clone, Debug)]
pub struct AuthConfig {
    /// The one public client of the desktop app.
    pub client_id: String,
    /// Private-use redirect URIs the client may use, compared exactly (the
    /// loopback form `http://127.0.0.1:{port}/...` is always allowed).
    pub redirect_uris: Vec<String>,
    /// The public client of browsers (`parla-web`).
    pub web_client_id: String,
    /// Extra redirect URIs of the browser client: `https` only, compared
    /// exactly. The page this server serves (`{public_url}/app/callback/`)
    /// and, in development, the loopback form are always allowed.
    pub web_redirect_uris: Vec<String>,
    pub access_ttl_s: u64,
    pub refresh_ttl_s: u64,
    /// Refresh lifetime of a browser session (`chat` scope only). Not
    /// decided by the owner yet: it follows the desktop's for now.
    pub web_refresh_ttl_s: u64,
    pub code_ttl_s: u64,
    /// Lifetime of a signed-in browser session.
    pub web_session_ttl_s: u64,
    /// Lifetime of a browser session that has not signed in.
    pub anon_session_ttl_s: u64,
    /// Anonymous browser sessions one address may hold (its oldest go
    /// first); 0 means no per-address cap.
    pub anon_sessions_per_addr: u32,
    pub invite_ttl_s: u64,
    pub reset_ttl_s: u64,
    pub verify_ttl_s: u64,
    pub argon: ArgonParams,
    pub throttle: ThrottleConfig,
    /// Offer email and password sign-in.
    pub password_login: bool,
    /// Fixed setup token (otherwise a random one is printed on start).
    pub setup_token: Option<String>,
    /// Name shown in authenticator apps.
    pub totp_issuer: String,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            client_id: "parla-desktop".into(),
            redirect_uris: vec!["parla://auth/callback".into()],
            web_client_id: "parla-web".into(),
            web_redirect_uris: vec![],
            access_ttl_s: 3600,
            refresh_ttl_s: 90 * 24 * 3600,
            web_refresh_ttl_s: 90 * 24 * 3600,
            code_ttl_s: 60,
            web_session_ttl_s: 8 * 3600,
            anon_session_ttl_s: 1800,
            anon_sessions_per_addr: 50,
            invite_ttl_s: 7 * 24 * 3600,
            reset_ttl_s: 3600,
            verify_ttl_s: 900,
            argon: ArgonParams::default(),
            throttle: ThrottleConfig::default(),
            password_login: true,
            setup_token: None,
            totp_issuer: "Parla".into(),
        }
    }
}

type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// Storage kind and id of the first-run setup token. A configured token never
/// expires; a generated one lives [`SETUP_TTL_US`].
const SETUP_KIND: &str = "setup";
const SETUP_ID: &str = "token";
const NEVER_US: u64 = 1 << 62;
/// How long a generated setup token is valid: a day.
pub const SETUP_TTL_US: u64 = 24 * 3_600 * SEC;

pub struct Auth {
    pub cfg: AuthConfig,
    clock: Arc<dyn Clock>,
    pub throttle: Throttle,
    mailer: RwLock<Arc<dyn Mailer>>,
    seclog: RwLock<Sink>,
    console: RwLock<Sink>,
    /// A fixed storage for the convenience methods that take no organisation
    /// (a standalone `Auth`, tests). Request paths never use it: they go
    /// through [`Auth::in_org`] with the organisation the request resolved to.
    store: OnceLock<Arc<dyn crate::store::Storage>>,
    /// Where the no-organisation convenience methods find the process's
    /// default organisation when no fixed storage was given. Looked up on
    /// every call, never cached.
    resolver: OnceLock<Arc<dyn OrgResolver<dyn crate::store::Storage>>>,
    /// Who is shown the action records the throttle commits.
    observers: OnceLock<Arc<Observers>>,
    /// Organisations whose first-run setup is known to be over (they have an
    /// owner): the setup page does not look again. Bounded; cleared when full.
    settled: Mutex<Settled>,
    dummy_hash: String,
    /// The key provider: sealers (password pepper, sealed fields) are made
    /// per organisation from it, on use.
    keys: RwLock<Option<Arc<dyn KeyProvider>>>,
    clock_tx: watch::Sender<u64>,
    /// Bounds the password hashing running at once (memory-hard work).
    argon_slots: Arc<tokio::sync::Semaphore>,
    /// Bounds the password requests in flight (hashing plus those queued
    /// for it); more are answered `503`.
    argon_admit: Arc<tokio::sync::Semaphore>,
    /// Each organisation's share of the two limits above, so one cannot take
    /// them all (bounded; the least recently used entry is dropped).
    org_slots: Mutex<OrgSlots>,
    cores: usize,
}

/// Organisations whose hashing share is tracked.
const ORG_SLOTS_MAX: usize = 256;

#[derive(Default)]
struct OrgSlots {
    tick: u64,
    map: std::collections::HashMap<String, OrgShare>,
}

/// One organisation's hashing and admission slots, with the sizes they were
/// last set to (resized when the number of organisations served changes).
struct OrgShare {
    used: u64,
    hash: Arc<tokio::sync::Semaphore>,
    admit: Arc<tokio::sync::Semaphore>,
    hash_size: usize,
    admit_size: usize,
}

/// Moves a semaphore to `target` permits. Permits in use are not taken back:
/// the shrink completes as they return (the size recorded is what is left).
fn resize(sem: &tokio::sync::Semaphore, size: &mut usize, target: usize) {
    if target > *size {
        sem.add_permits(target - *size);
        *size = target;
    } else if target < *size {
        let gone = sem.forget_permits(*size - target);
        *size -= gone;
    }
}

/// A password request admitted: held until the handler is done.
pub struct Admission {
    _org: Option<tokio::sync::OwnedSemaphorePermit>,
    _global: tokio::sync::OwnedSemaphorePermit,
}

impl Auth {
    /// Test hook: sets how many finished setups are remembered.
    #[doc(hidden)]
    pub fn set_settled_max(&self, max: usize) {
        self.settled.lock().unwrap_or_else(|p| p.into_inner()).max = max;
    }

    /// Test hook: remembers `id` as settled (evicting the least recently used).
    #[doc(hidden)]
    pub fn settled_insert(&self, id: &str) {
        self.settled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned());
    }

    /// Test hook: whether `id` is remembered as settled (counts as a use).
    #[doc(hidden)]
    pub fn settled_contains(&self, id: &str) -> bool {
        self.settled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(id)
    }

    pub fn new(cfg: AuthConfig, clock: Arc<dyn Clock>) -> Self {
        let dummy_hash =
            password::hash(&cfg.argon, &tokens::random_token(16)).unwrap_or_else(|_| String::new());
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        let stderr: Sink = Arc::new(|l| eprintln!("{l}"));
        Self {
            throttle: Throttle::new(cfg.throttle.clone()),
            cfg,
            clock,
            mailer: RwLock::new(Arc::new(NoopMailer)),
            seclog: RwLock::new(stderr.clone()),
            console: RwLock::new(stderr),
            store: OnceLock::new(),
            resolver: OnceLock::new(),
            observers: OnceLock::new(),
            settled: Mutex::new(Settled::new(SETTLED_MAX)),
            dummy_hash,
            keys: RwLock::new(None),
            clock_tx: watch::channel(0).0,
            argon_slots: Arc::new(tokio::sync::Semaphore::new(cores)),
            argon_admit: Arc::new(tokio::sync::Semaphore::new(cores * 2)),
            org_slots: Mutex::new(OrgSlots::default()),
            cores,
        }
    }

    /// Gives the no-organisation convenience methods a fixed storage
    /// (standalone use and tests).
    pub fn set_store(&self, s: Arc<dyn crate::store::Storage>) {
        let _ = self.store.set(s);
    }

    /// Lets the convenience methods find the process's default organisation.
    pub fn set_resolver(&self, r: Arc<dyn OrgResolver<dyn crate::store::Storage>>) {
        let _ = self.resolver.set(r);
    }

    /// Shows the records of throttled and failed sign-ins to `o`.
    pub(crate) fn set_observers(&self, o: Arc<Observers>) {
        let _ = self.observers.set(o);
    }

    /// The sign-in state of one organisation: throttle counters, passkey
    /// challenges and the setup token live in that organisation's storage.
    pub fn in_org(&self, org: &OrgContext<dyn crate::store::Storage>) -> OrgAuth<'_> {
        OrgAuth {
            auth: self,
            org_id: Some(org.org_id.clone()),
            store: Some(org.storage.clone()),
        }
    }

    /// The process's default organisation (what the resolver answers for no
    /// host and `/`), or the fixed storage of [`set_store`](Self::set_store).
    /// For start-up and tests; never for a request.
    fn default_org(&self) -> OrgAuth<'_> {
        if let Some(s) = self.store.get() {
            return OrgAuth {
                auth: self,
                org_id: None,
                store: Some(s.clone()),
            };
        }
        let org = self.resolver.get().and_then(|r| r.resolve(None, "/"));
        OrgAuth {
            auth: self,
            org_id: org.as_ref().map(|o| o.org_id.clone()),
            store: org.map(|o| o.storage),
        }
    }

    /// Outstanding passkey challenges of the default organisation.
    pub fn passkeys(&self) -> passkey::Challenges {
        self.default_org().passkeys()
    }

    /// [`OrgAuth::throttle_reserve`] for the default organisation.
    pub async fn throttle_reserve(
        &self,
        keys: &[(&str, u32)],
    ) -> Result<Vec<crate::store::ThrottleHold>, Denied> {
        self.default_org().throttle_reserve(keys).await
    }

    pub async fn throttle_fail(&self, key: &str, free: u32) {
        self.default_org().throttle_fail(key, free).await;
    }

    pub async fn throttle_fail_many(&self, keys: &[(String, u32)]) {
        self.default_org().throttle_fail_many(keys).await;
    }

    pub async fn throttle_fails(&self, key: &str) -> u32 {
        self.default_org().throttle_fails(key).await
    }

    pub async fn throttle_succeed(&self, key: &str) {
        self.default_org().throttle_succeed(key).await;
    }

    pub async fn throttle_succeed_many(&self, keys: &[String]) {
        self.default_org().throttle_succeed_many(keys).await;
    }

    /// A place for one more password request, or `None` when the server
    /// has as many as it can work on: the endpoint then answers `503`.
    pub fn admit_password_request(&self, org: Option<&str>) -> Option<Admission> {
        let own = match org {
            Some(o) => Some(self.org_semaphores(o).1.try_acquire_owned().ok()?),
            None => None,
        };
        Some(Admission {
            _org: own,
            _global: self.argon_admit.clone().try_acquire_owned().ok()?,
        })
    }

    /// The hashing and admission semaphores of one organisation. With one
    /// organisation they are as large as the process's; with several each
    /// gets half, so one never starves the rest. The share follows the
    /// number of organisations served now, at every call.
    fn org_semaphores(
        &self,
        org: &str,
    ) -> (Arc<tokio::sync::Semaphore>, Arc<tokio::sync::Semaphore>) {
        let cores = self.cores.max(1);
        let several = self.resolver.get().is_some_and(|r| r.org_ids().len() > 1);
        let (slots, admit) = if several {
            ((cores / 2).max(1), cores)
        } else {
            (cores, cores * 2)
        };
        let mut g = self.org_slots.lock().unwrap_or_else(|p| p.into_inner());
        g.tick += 1;
        let t = g.tick;
        if !g.map.contains_key(org) {
            if g.map.len() >= ORG_SLOTS_MAX
                && let Some(old) = g
                    .map
                    .iter()
                    .min_by_key(|(_, v)| v.used)
                    .map(|(k, _)| k.clone())
            {
                g.map.remove(&old);
            }
            g.map.insert(
                org.to_owned(),
                OrgShare {
                    used: t,
                    hash: Arc::new(tokio::sync::Semaphore::new(slots)),
                    admit: Arc::new(tokio::sync::Semaphore::new(admit)),
                    hash_size: slots,
                    admit_size: admit,
                },
            );
        }
        let e = g.map.get_mut(org).expect("inserted above");
        e.used = t;
        resize(&e.hash, &mut e.hash_size, slots);
        resize(&e.admit, &mut e.admit_size, admit);
        (e.hash.clone(), e.admit.clone())
    }

    pub fn now_us(&self) -> u64 {
        self.clock.now_us()
    }

    pub fn now_s(&self) -> u64 {
        self.clock.now_us() / SEC
    }

    pub fn mailer(&self) -> Arc<dyn Mailer> {
        self.mailer
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_mailer(&self, m: Arc<dyn Mailer>) {
        *self.mailer.write().unwrap_or_else(|p| p.into_inner()) = m;
    }

    /// Where security events go (default: standard error).
    pub fn set_log_sink(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.seclog.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(f);
    }

    /// Where operator announcements go, such as the setup token (default:
    /// standard error).
    pub fn set_console(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.console.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(f);
    }

    /// One security log line: an event name and identifier pairs. Values are
    /// ids (user, device, workspace), never secrets, names or addresses.
    pub fn log(&self, event: &str, fields: &[(&str, &str)]) {
        let mut line = format!("security event={event}");
        for (k, v) in fields {
            line.push(' ');
            line.push_str(k);
            line.push('=');
            line.extend(
                v.chars()
                    .take(64)
                    .map(|c| if c.is_ascii_graphic() { c } else { '_' }),
            );
        }
        let sink = self
            .seclog
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        sink(&line);
    }

    // ---- first-owner setup (the default organisation; see `OrgAuth`) ----

    /// [`OrgAuth::open_setup`] for the default organisation.
    pub fn open_setup(&self) {
        self.default_org().open_setup();
    }

    /// [`OrgAuth::announce_setup`] for the default organisation.
    pub fn announce_setup(&self) {
        self.default_org().announce_setup();
    }

    pub async fn setup_open(&self) -> bool {
        self.default_org().setup_open().await
    }

    pub async fn setup_token_ok(&self, given: &str) -> bool {
        self.default_org().setup_token_ok(given).await
    }

    pub async fn close_setup(&self) {
        self.default_org().close_setup().await;
    }

    fn console_sink(&self) -> Sink {
        self.console
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    // ---- passwords (CPU heavy: off the async threads) ----

    /// Turns on the password pepper (and sealed fields) through `keys`: each
    /// organisation gets its own sealer, made from them when it is needed.
    pub fn set_keys(&self, keys: Arc<dyn KeyProvider>) {
        *self.keys.write().unwrap_or_else(|p| p.into_inner()) = Some(keys);
    }

    /// The sealer of organisation `org`, when encryption is on.
    pub fn sealer(&self, org: &str) -> Option<Arc<crate::crypt::Sealer>> {
        self.keys
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .filter(|k| k.enabled())
            .map(|k| Arc::new(crate::crypt::Sealer::new(k, org)))
    }

    /// True when `stored` is not hashed under the current pepper of `org` (no
    /// pepper yet, or an older key): sign-in then stores a fresh hash.
    pub fn password_needs_upgrade(&self, org: &str, stored: &str) -> bool {
        self.sealer(org)
            .is_some_and(|s| s.enabled() && s.pepper_stale(stored))
    }

    /// Hashes a password for organisation `org`. With a master key configured
    /// the password is first run through HMAC-SHA256 under the organisation's
    /// pepper key and the stored string carries a `pp1:<key id>:` marker;
    /// without one it is a plain PHC string.
    pub async fn hash_password(&self, org: &str, pw: &str) -> Result<String, String> {
        let (params, pw, sealer) = (self.cfg.argon.clone(), pw.to_owned(), self.sealer(org));
        let own = self
            .org_semaphores(org)
            .0
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        let slot = self
            .argon_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || {
            let _slot = (own, slot);
            match sealer.as_deref().map(|s| s.pepper(&pw)).transpose()? {
                Some(Some((pre, marker))) => {
                    password::hash(&params, &pre).map(|h| format!("{marker}{h}"))
                }
                _ => password::hash(&params, &pw),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Checks a password of organisation `org`. With no stored hash it still
    /// does the work, so an unknown account costs the same time as a wrong
    /// password.
    pub async fn verify_password(&self, org: &str, phc: Option<&str>, pw: &str) -> bool {
        let known = phc.is_some();
        let phc = phc.map_or_else(|| self.dummy_hash.clone(), str::to_owned);
        let (pw, sealer) = (pw.to_owned(), self.sealer(org));
        let Ok(own) = self.org_semaphores(org).0.acquire_owned().await else {
            return false;
        };
        let Ok(slot) = self.argon_slots.clone().acquire_owned().await else {
            return false;
        };
        let ok = tokio::task::spawn_blocking(move || {
            let _slot = (own, slot);
            match crate::crypt::parse_marker(&phc) {
                Some((id, inner)) => sealer
                    .and_then(|s| s.pepper_for(id, &pw).ok())
                    .is_some_and(|pre| password::verify(inner, &pre)),
                None => password::verify(&phc, &pw),
            }
        })
        .await
        .unwrap_or(false);
        ok && known
    }

    // ---- clock ----

    /// Tells open sockets the clock moved (tests); a socket then rechecks its
    /// token's expiry. In production nothing calls this.
    pub fn clock_moved(&self) {
        self.clock_tx.send_modify(|v| *v += 1);
    }

    pub fn clock_watch(&self) -> watch::Receiver<u64> {
        self.clock_tx.subscribe()
    }
}

/// Most organisations whose finished setup is remembered.
const SETTLED_MAX: usize = 1024;

/// The organisations whose setup is over: bounded, the least recently used
/// one is forgotten when another is added (it is looked at again on use).
struct Settled {
    max: usize,
    tick: u64,
    ids: std::collections::HashMap<String, u64>,
}

impl Settled {
    fn new(max: usize) -> Self {
        Self {
            max,
            tick: 0,
            ids: std::collections::HashMap::new(),
        }
    }

    fn contains(&mut self, id: &str) -> bool {
        self.tick += 1;
        let t = self.tick;
        match self.ids.get_mut(id) {
            Some(u) => {
                *u = t;
                true
            }
            None => false,
        }
    }

    fn insert(&mut self, id: String) {
        self.tick += 1;
        if !self.ids.contains_key(&id)
            && self.ids.len() >= self.max
            && let Some(old) = self
                .ids
                .iter()
                .min_by_key(|(_, u)| **u)
                .map(|(k, _)| k.clone())
        {
            self.ids.remove(&old);
        }
        self.ids.insert(id, self.tick);
    }
}

/// Opens setup in `s`: the configured token (only for the default
/// organisation, see [`OrgAuth::open_setup`]) replaces whatever is stored; a
/// generated one is kept while it lives.
fn open_setup_in(s: &dyn crate::store::Storage, now: u64, configured: Option<&str>) {
    let st = crate::store::sql(s);
    match configured {
        Some(t) => {
            let _ = st.auth_state_put(SETUP_KIND, SETUP_ID, t, NEVER_US, 1);
        }
        None => {
            let token = tokens::random_token(24);
            let _ = st.auth_state_put_new(SETUP_KIND, SETUP_ID, &token, now + SETUP_TTL_US);
        }
    }
}

/// The sign-in state of one organisation (see [`Auth::in_org`]): everything
/// here reads and writes that organisation's storage and no other.
pub struct OrgAuth<'a> {
    auth: &'a Auth,
    org_id: Option<String>,
    store: Option<Arc<dyn crate::store::Storage>>,
}

impl OrgAuth<'_> {
    fn with_store<T>(&self, default: T, f: impl FnOnce(&dyn crate::store::Storage) -> T) -> T {
        match &self.store {
            Some(s) => f(&**s),
            None => default,
        }
    }

    /// Runs `f` on the blocking pool with the organisation's storage (or
    /// answers `default` when there is none): the throttle, challenge and
    /// setup-token calls write to the database, which must not happen on an
    /// async worker thread.
    async fn off<T: Send + 'static>(
        &self,
        default: T,
        f: impl FnOnce(&dyn crate::store::Storage) -> T + Send + 'static,
    ) -> T {
        match &self.store {
            Some(s) => crate::store::blocking(s, move |s| f(s)).await,
            None => default,
        }
    }

    /// Outstanding passkey challenges (rows of the organisation's database).
    pub fn passkeys(&self) -> passkey::Challenges {
        passkey::Challenges::new(self.store.clone())
    }

    /// `Err` while one of `keys` is locked out ([`Denied::Locked`]) or when
    /// the counters cannot be written ([`Denied::Unavailable`]); otherwise
    /// charges an attempt to each (see [`Throttle::reserve`]).
    pub async fn throttle_reserve(
        &self,
        keys: &[(&str, u32)],
    ) -> Result<Vec<crate::store::ThrottleHold>, Denied> {
        let now = self.auth.now_us();
        let (t, keys) = (
            self.auth.throttle.clone(),
            keys.iter()
                .map(|(k, f)| ((*k).to_owned(), *f))
                .collect::<Vec<_>>(),
        );
        let observers = self.auth.observers.get().cloned();
        self.off(Ok(Vec::new()), move |s| {
            let keys: Vec<(&str, u32)> = keys.iter().map(|(k, f)| (k.as_str(), *f)).collect();
            let (held, records) = t.reserve(s, &keys, now)?;
            if let Some(o) = observers {
                deliver(&o, &records);
            }
            Ok(held)
        })
        .await
    }

    /// Ends a reserved attempt that succeeded (see [`Throttle::settle`]).
    pub async fn throttle_settle(&self, held: Vec<crate::store::ThrottleHold>, clear: Vec<String>) {
        let (t, now) = (self.auth.throttle.clone(), self.auth.now_us());
        self.off((), move |s| t.settle(s, &held, &clear, now)).await;
    }

    /// See [`Throttle::keep_failure`].
    pub async fn throttle_keep_failure(
        &self,
        id: &str,
        hold: crate::store::ThrottleHold,
        expires: u64,
    ) {
        let (t, now) = (self.auth.throttle.clone(), self.auth.now_us());
        let id = id.to_owned();
        self.off((), move |s| t.keep_failure(s, &id, &hold, now, expires))
            .await;
    }

    /// See [`Throttle::keep_attempt`].
    pub async fn throttle_keep_attempt(
        &self,
        id: &str,
        hold: crate::store::ThrottleHold,
        expires: u64,
    ) {
        let (t, now) = (self.auth.throttle.clone(), self.auth.now_us());
        let id = id.to_owned();
        self.off((), move |s| t.keep_attempt(s, &id, &hold, now, expires))
            .await;
    }

    /// See [`Throttle::take_back`].
    pub async fn throttle_take_back(&self, id: &str) {
        let (t, now) = (self.auth.throttle.clone(), self.auth.now_us());
        let id = id.to_owned();
        self.off((), move |s| t.take_back(s, &id, now)).await;
    }

    pub async fn throttle_fail(&self, key: &str, free: u32) {
        self.throttle_fail_many(&[(key.to_owned(), free)]).await;
    }

    /// Records a failure for each key in one transaction.
    pub async fn throttle_fail_many(&self, keys: &[(String, u32)]) {
        self.throttle_fail_recorded(keys, None).await;
    }

    /// [`throttle_fail_many`](Self::throttle_fail_many) with the record of
    /// the failure, in the same transaction.
    pub async fn throttle_fail_recorded(&self, keys: &[(String, u32)], record: Option<NewAction>) {
        let now = self.auth.now_us();
        let (t, keys) = (self.auth.throttle.clone(), keys.to_vec());
        let observers = self.auth.observers.get().cloned();
        self.off((), move |s| {
            let records = t.fail_many(s, &keys, now, record);
            if let Some(o) = observers {
                deliver(&o, &records);
            }
        })
        .await;
    }

    pub async fn throttle_fails(&self, key: &str) -> u32 {
        let (t, key) = (self.auth.throttle.clone(), key.to_owned());
        self.off(0, move |s| t.fails(s, &key)).await
    }

    pub async fn throttle_succeed(&self, key: &str) {
        self.throttle_succeed_many(&[key.to_owned()]).await;
    }

    /// Forgets each key in one transaction.
    pub async fn throttle_succeed_many(&self, keys: &[String]) {
        let (t, keys) = (self.auth.throttle.clone(), keys.to_vec());
        self.off((), move |s| t.succeed_many(s, &keys)).await;
    }

    /// Opens setup on an empty database. A configured token replaces whatever
    /// an earlier start stored and stays valid until an owner exists. Without
    /// one, a random token is generated that is valid for
    /// [`SETUP_TTL_US`]: one stored by an earlier start stands while it lives
    /// and is replaced once it has expired or is absent.
    /// [`announce_setup`](Self::announce_setup) prints it.
    pub fn open_setup(&self) {
        let now = self.auth.now_us();
        let configured = self.configured_setup_token();
        self.with_store((), |s| open_setup_in(s, now, configured.as_deref()));
    }

    /// The configured setup token applies to the default organisation only:
    /// any other organisation gets a generated one, so one token never
    /// claims two organisations.
    fn configured_setup_token(&self) -> Option<String> {
        let token = self.auth.cfg.setup_token.clone()?;
        let default = self
            .auth
            .resolver
            .get()
            .and_then(|r| r.resolve(None, "/"))
            .map(|o| o.org_id);
        match (&self.org_id, default) {
            (None, _) => Some(token),
            (Some(id), Some(d)) if *id == d => Some(token),
            (Some(_), None) if self.auth.resolver.get().is_none() => Some(token),
            _ => None,
        }
    }

    fn setup_token(&self) -> Option<String> {
        self.with_store(None, |s| {
            crate::store::sql(s)
                .auth_state_get(SETUP_KIND, SETUP_ID, self.auth.now_us())
                .ok()
                .flatten()
        })
    }

    /// Prints the setup token on the console (the operator's log) while setup
    /// is open. This is the one place a secret is written out, on purpose:
    /// it is how the operator learns it. `label` names the organisation when
    /// the process serves one that is not its default.
    pub fn announce_setup(&self) {
        self.announce(None);
    }

    fn announce(&self, label: Option<&str>) {
        let Some(token) = self.setup_token() else {
            return;
        };
        self.announce_token(label, &token);
    }

    fn announce_token(&self, label: Option<&str>, token: &str) {
        let sink = self.auth.console_sink();
        sink(&match label {
            None => format!(
                "parla-server: this server has no owner yet. Open /setup in a browser and enter the setup token: {token}"
            ),
            Some(id) => format!(
                "parla-server: organisation {id} has no owner yet. Open /setup on its address and enter the setup token: {token}"
            ),
        });
    }

    /// Opens setup (and announces the token) for an organisation that has no
    /// owner and no token yet: one that appeared after start, or whose
    /// start-up token has lapsed. Does nothing once an owner exists.
    pub async fn ensure_setup(&self) {
        let Some(id) = self.org_id.clone() else {
            return;
        };
        if self
            .auth
            .settled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&id)
        {
            return;
        }
        if self.setup_open().await {
            return;
        }
        let empty = self
            .off(false, |s| {
                crate::store::sql(s).user_count().is_ok_and(|n| n == 0)
            })
            .await;
        if !empty {
            self.auth
                .settled
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(id);
            return;
        }
        // On the blocking pool, like the lookups above.
        let now = self.auth.now_us();
        let configured = self.configured_setup_token();
        self.off((), move |s| open_setup_in(s, now, configured.as_deref()))
            .await;
        if let Some(token) = self.setup_token_async().await {
            self.announce_token(self.org_id.as_deref(), &token);
        }
    }

    pub async fn setup_open(&self) -> bool {
        self.setup_token_async().await.is_some()
    }

    pub async fn setup_token_ok(&self, given: &str) -> bool {
        let given = given.trim().to_owned();
        self.setup_token_async()
            .await
            .is_some_and(|t| tokens::ct_eq_str(&t, &given))
    }

    pub async fn close_setup(&self) {
        self.off((), |s| {
            let _ = crate::store::sql(s).auth_state_clear(SETUP_KIND);
        })
        .await;
    }

    async fn setup_token_async(&self) -> Option<String> {
        let now = self.auth.now_us();
        self.off(None, move |s| {
            crate::store::sql(s)
                .auth_state_get(SETUP_KIND, SETUP_ID, now)
                .ok()
                .flatten()
        })
        .await
    }
}
