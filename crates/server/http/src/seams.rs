//! Extension seams (spec 11): the places where another program can
//! replace a part of the server, and the builder that assembles a server from
//! such replacements.
//!
//! The traits live in `parla_server_ext`. Each has a built-in implementation
//! here or in the module that owns the feature, and `AppState` holds it
//! behind an `Arc<dyn Trait>`:
//!
//! | Seam | Held as | Built-in |
//! |---|---|---|
//! | `OrgResolver` | `AppState::resolver` | [`crate::orgs::SingleOrg`] |
//! | `ConversationHome` | `Seams::conversation_home` | [`LocalHome`] |
//! | `TokenValidator` | `AppState::tokens` | [`crate::auth::Validator`] |
//! | `Bus` | `AppState::bus` | [`crate::realtime::LocalBus`] |
//! | `Authenticator` | `Seams::authenticator` | [`PasswordAuthenticator`] |
//! | `RedirectSignIn` | `Seams::redirect_sign_ins` | none |
//! | `PolicyProvider` | `Seams::policy` | `RolePolicies` |
//! | `MessageHook` | `Seams::hooks` | none |
//! | `EventObserver` | `Seams::observers` | none (the structured log stays) |
//! | `RouterExt` | `Seams::extensions` | none |
//! | `KeyProvider` | `Seams::keys` | [`crate::crypt::MasterKeyProvider`] or `NoKeys` |
//! | `MediaServer` | `Seams::media` | `NoMedia` |
//! | `PresenceSource` | `People::presence` | `PresenceHub` |
//! | `JobSource` | `Seams::job_sources` | none |
//! | `JobSchedule` | `Jobs` (`SeamParts::job_schedule`) | the organisations the resolver serves, in-process wake |
//! | `Storage`, `BlobStore` | the resolver's organisation | SQLite, disk |
//!
//! [`Server::builder`] is the entry point for an external crate.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use parla_server_ext::{
    Authenticator, BlobStore, ConversationHome, EventObserver, ExtRequest, HookContext,
    JobSchedule, JobSource, KeyProvider, MediaServer, MessageChange, MessageHook, NoKeys, NoMedia,
    ObservedEvent, OrgContext, PolicyContext, PolicyProvider, PresenceSource, RedirectSignIn,
    RolePolicies, RouterExt, SignIn, TokenValidator,
};
use protocol::{EditMessage, ExtensionInfo, Message, Policies, PostMessage};
use tokio::net::TcpListener;

use crate::auth::Auth;
use crate::crypt::Sealer;
use crate::http::{ApiError, ApiResult};
use crate::realtime::{Bus, BusMessage};
use crate::state::AppState;
use crate::store::{Clock, Storage, blocking, sql};

/// One part of the server that can be left out of a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The protocol's HTTP routes, except the event socket.
    Api,
    /// The event socket (and the presence timer that serves it).
    Events,
    /// The OAuth issuer, the sign-in pages and passkeys.
    Identity,
    /// Health and metrics on the main listener.
    Ops,
    /// The job scheduler (scheduled messages, reminders, housekeeping).
    Jobs,
    /// The link-preview workers.
    Previews,
    /// The extension job sources (outbound delivery loops).
    Delivery,
    /// The status-expiry timer.
    StatusExpiry,
    /// The call media relay: its route, its WebTransport listener and its
    /// departure deadline (spec 8.6.3).
    Media,
}

impl Part {
    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The set of parts a server runs: router groups and background loops.
/// A part that is off answers `404` for its routes and starts no task.
/// `Parts::all()` is the default. For tests and for splitting a process
/// along these lines; there is no configuration key for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts(u16);

impl Parts {
    pub fn all() -> Self {
        Self((1 << 9) - 1)
    }

    pub fn none() -> Self {
        Self(0)
    }

    pub fn with(self, p: Part) -> Self {
        Self(self.0 | p.bit())
    }

    pub fn without(self, p: Part) -> Self {
        Self(self.0 & !p.bit())
    }

    pub fn contains(self, p: Part) -> bool {
        self.0 & p.bit() != 0
    }
}

impl Default for Parts {
    fn default() -> Self {
        Self::all()
    }
}

/// Seams the caller may replace; `None` and empty lists mean the built-in.
#[derive(Default)]
pub struct SeamParts {
    /// The parts to run; all by default.
    pub parts: Parts,
    pub conversation_home: Option<Arc<dyn ConversationHome<dyn Storage>>>,
    pub authenticator: Option<Arc<dyn Authenticator<dyn Storage>>>,
    pub redirect_sign_ins: Vec<Arc<dyn RedirectSignIn<dyn Storage>>>,
    pub policy: Option<Arc<dyn PolicyProvider>>,
    pub hooks: Vec<Arc<dyn MessageHook>>,
    pub observers: Vec<Arc<dyn EventObserver>>,
    pub extensions: Vec<Arc<dyn RouterExt>>,
    pub keys: Option<Arc<dyn KeyProvider>>,
    pub media: Option<Arc<dyn MediaServer>>,
    pub presence: Option<Arc<dyn PresenceSource>>,
    pub job_sources: Vec<Arc<dyn JobSource<dyn Storage>>>,
    pub job_schedule: Option<Arc<dyn JobSchedule>>,
}

/// The seams in use, each resolved to a replacement or the built-in.
pub struct Seams {
    pub parts: Parts,
    pub conversation_home: Arc<dyn ConversationHome<dyn Storage>>,
    pub authenticator: Arc<dyn Authenticator<dyn Storage>>,
    pub redirect_sign_ins: Vec<Arc<dyn RedirectSignIn<dyn Storage>>>,
    pub policy: Arc<dyn PolicyProvider>,
    pub hooks: Vec<Arc<dyn MessageHook>>,
    pub observers: Arc<Vec<Arc<dyn EventObserver>>>,
    pub extensions: Vec<Arc<dyn RouterExt>>,
    pub keys: Arc<dyn KeyProvider>,
    /// Present when encryption at rest is on.
    pub sealer: Option<Arc<Sealer>>,
    pub media: Arc<dyn MediaServer>,
    pub job_sources: Vec<Arc<dyn JobSource<dyn Storage>>>,
}

impl Seams {
    /// Resolves `parts` against the built-ins. `auth` and the organisation id
    /// (when the resolver has a single one) are needed by the built-ins.
    pub(crate) fn resolve(
        parts: SeamParts,
        auth: &Arc<Auth>,
        org_id: Option<String>,
    ) -> Result<Self, String> {
        validate_extensions(&parts.extensions)?;
        validate_job_sources(&parts.job_sources)?;
        validate_record_names(&parts.extensions, &parts.job_sources)?;
        let keys: Arc<dyn KeyProvider> = parts.keys.unwrap_or_else(|| Arc::new(NoKeys));
        let sealer = match (keys.enabled(), org_id) {
            (true, Some(org)) => Some(Arc::new(Sealer::new(keys.clone(), org))),
            _ => None,
        };
        let authenticator = parts
            .authenticator
            .unwrap_or_else(|| Arc::new(PasswordAuthenticator::new(auth.clone())));
        validate_redirect_sign_ins(&parts.redirect_sign_ins, &authenticator.methods())?;
        // The password pepper and sealed fields: one sealer per organisation,
        // made from the keys when the organisation is served.
        if keys.enabled() {
            auth.set_keys(keys.clone());
        }
        Ok(Self {
            parts: parts.parts,
            conversation_home: parts
                .conversation_home
                .unwrap_or_else(|| Arc::new(LocalHome)),
            authenticator,
            redirect_sign_ins: parts.redirect_sign_ins,
            policy: parts.policy.unwrap_or_else(|| Arc::new(RolePolicies)),
            hooks: parts.hooks,
            observers: Arc::new(parts.observers),
            extensions: parts.extensions,
            keys,
            sealer,
            media: parts.media.unwrap_or_else(|| Arc::new(NoMedia)),
            job_sources: parts.job_sources,
        })
    }

    /// The methods that redirect the browser which `org_id` has.
    pub(crate) fn offered_redirects(
        &self,
        org_id: &str,
    ) -> Vec<Arc<dyn RedirectSignIn<dyn Storage>>> {
        let offered = |m: &&Arc<dyn RedirectSignIn<dyn Storage>>| m.offered(org_id);
        self.redirect_sign_ins
            .iter()
            .filter(offered)
            .cloned()
            .collect()
    }

    /// The method a sign-in through the form is recorded with: the first one
    /// the authenticator names.
    pub(crate) fn form_method(&self) -> String {
        let first = self.authenticator.methods().into_iter().next();
        first.unwrap_or_else(|| "password".to_owned())
    }
}

// -------------------------------------------------------- conversation home

/// The built-in conversation home: every conversation lives in its
/// organisation's own storage.
pub struct LocalHome;

impl ConversationHome<dyn Storage> for LocalHome {
    fn home(&self, _org_id: &str, _conversation_id: &str) -> Option<Arc<dyn Storage>> {
        None
    }
}

// ------------------------------------------------------------ authenticator

/// The built-in sign-in method: handle or email and password, with the
/// second-factor flag when the user enrolled one. Upgrades a stored hash to
/// the current pepper after a successful check.
pub struct PasswordAuthenticator {
    auth: Arc<Auth>,
}

impl PasswordAuthenticator {
    pub fn new(auth: Arc<Auth>) -> Self {
        Self { auth }
    }
}

impl Authenticator<dyn Storage> for PasswordAuthenticator {
    fn methods(&self) -> Vec<String> {
        if self.auth.cfg.password_login {
            vec!["password".to_owned()]
        } else {
            vec![]
        }
    }

    fn authenticate<'a>(
        &'a self,
        org: &'a OrgContext<dyn Storage>,
        form: &'a BTreeMap<String, String>,
    ) -> std::pin::Pin<Box<dyn Future<Output = SignIn> + Send + 'a>> {
        Box::pin(async move {
            let ident: String = form
                .get("identifier")
                .map_or("", String::as_str)
                .chars()
                .take(200)
                .collect();
            let found = blocking(&org.storage, move |s| {
                let Some(u) = sql(s).find_signin_user(&ident)? else {
                    return Ok(None);
                };
                let phc = sql(s).credential(&u.id, "password")?;
                // A confirmed authenticator or any registered passkey asks for
                // a second step.
                let mfa = sql(s).has_second_factor(&u.id)?;
                Ok::<_, crate::store::StoreError>(Some((u, phc, mfa)))
            })
            .await;
            let Ok(found) = found else {
                return SignIn::Rejected { user_id: None };
            };
            let pw = form.get("password").map_or("", String::as_str);
            let phc = found.as_ref().and_then(|(_, p, _)| p.clone());
            let ok = self
                .auth
                .verify_password(&org.org_id, phc.as_deref(), pw)
                .await;
            match found {
                Some((user, phc, mfa)) if ok && !user.deactivated => {
                    if let Some(old) = phc
                        && self.auth.password_needs_upgrade(&org.org_id, &old)
                        && let Ok(fresh) = self.auth.hash_password(&org.org_id, pw).await
                    {
                        let id = user.id.clone();
                        let _ = blocking(&org.storage, move |s| {
                            sql(s).set_credential(&id, "password", &fresh)
                        })
                        .await;
                    }
                    SignIn::Accepted {
                        user_id: user.id,
                        second_factor: mfa,
                    }
                }
                other => SignIn::Rejected {
                    user_id: other.map(|(u, _, _)| u.id),
                },
            }
        })
    }
}

// ------------------------------------------------------------- event observer

/// Wraps the bus: every committed row is shown to the observers (ids only)
/// before it is published.
pub struct ObservingBus {
    inner: Arc<dyn Bus>,
    observers: Arc<Vec<Arc<dyn EventObserver>>>,
}

impl ObservingBus {
    pub fn wrap(inner: Arc<dyn Bus>, observers: &Arc<Vec<Arc<dyn EventObserver>>>) -> Arc<dyn Bus> {
        if observers.is_empty() {
            return inner;
        }
        Arc::new(Self {
            inner,
            observers: observers.clone(),
        })
    }
}

impl parla_server_ext::Bus<BusMessage> for ObservingBus {
    fn publish(&self, msg: BusMessage) {
        if let BusMessage::Durable { key, rows } = &msg {
            for r in rows {
                let e = ObservedEvent {
                    org: &key.org,
                    workspace: &r.workspace,
                    seq: r.seq,
                    kind: &r.kind,
                    conversation: r.conversation.as_deref(),
                };
                for o in self.observers.iter() {
                    o.event(&e);
                }
            }
        }
        self.inner.publish(msg);
    }

    fn attach(&self, sink: Arc<dyn parla_server_ext::BusSink<BusMessage>>) {
        self.inner.attach(sink);
    }
}

// ------------------------------------------------------------ hooks, policy

/// Policy and message hooks around posts the server makes itself (automatic
/// replies): the blocking write path waits for the async hooks on `handle`.
pub(crate) struct ServerPostGate {
    org: String,
    hooks: Vec<Arc<dyn MessageHook>>,
    policy: Arc<dyn parla_server_ext::PolicyProvider>,
    handle: tokio::runtime::Handle,
}

impl crate::store::PostGate for ServerPostGate {
    fn before(
        &self,
        ws: &str,
        conv: &str,
        user: &str,
        mut post: PostMessage,
    ) -> Result<PostMessage, String> {
        let ctx = PolicyContext {
            org: &self.org,
            workspace: ws,
            user,
            role: "member",
        };
        if let Some(reason) = self.policy.check(&ctx, "post") {
            return Err(reason);
        }
        let hctx = HookContext {
            org: self.org.clone(),
            workspace: ws.to_owned(),
            conversation: conv.to_owned(),
            user: user.to_owned(),
        };
        for h in &self.hooks {
            post = self
                .handle
                .block_on(h.before_post(&hctx, post))
                .map_err(|r| r.message)?;
        }
        Ok(post)
    }

    fn after(&self, ws: &str, conv: &str, user: &str, message: Message) {
        if self.hooks.is_empty() {
            return;
        }
        let hctx = HookContext {
            org: self.org.clone(),
            workspace: ws.to_owned(),
            conversation: conv.to_owned(),
            user: user.to_owned(),
        };
        let hooks = self.hooks.clone();
        self.handle.spawn(async move {
            for h in &hooks {
                h.after_commit(&hctx, &MessageChange::Posted(message.clone()))
                    .await;
            }
        });
    }
}

impl AppState {
    pub(crate) fn post_gate(&self, org: &str) -> ServerPostGate {
        ServerPostGate {
            org: org.to_owned(),
            hooks: self.seams.hooks.clone(),
            policy: self.seams.policy.clone(),
            handle: tokio::runtime::Handle::current(),
        }
    }

    /// True when at least one message hook is installed.
    pub fn has_hooks(&self) -> bool {
        !self.seams.hooks.is_empty()
    }

    pub async fn hook_post(
        &self,
        ctx: &HookContext,
        mut post: PostMessage,
    ) -> ApiResult<PostMessage> {
        for h in &self.seams.hooks {
            post = h
                .before_post(ctx, post)
                .await
                .map_err(|r| ApiError::field("text", r.message))?;
        }
        Ok(post)
    }

    pub async fn hook_edit(
        &self,
        ctx: &HookContext,
        current: &Message,
        mut edit: EditMessage,
    ) -> ApiResult<EditMessage> {
        for h in &self.seams.hooks {
            edit = h
                .before_edit(ctx, current, edit)
                .await
                .map_err(|r| ApiError::field("text", r.message))?;
        }
        Ok(edit)
    }

    pub async fn hook_delete(&self, ctx: &HookContext, message: &Message) -> ApiResult<()> {
        for h in &self.seams.hooks {
            h.before_delete(ctx, message)
                .await
                .map_err(|r| ApiError::field("text", r.message))?;
        }
        Ok(())
    }

    /// Tells the hooks a change committed. Runs after the response is ready
    /// to go; it cannot affect the change.
    pub fn hooks_after(&self, ctx: HookContext, change: MessageChange) {
        if self.seams.hooks.is_empty() {
            return;
        }
        let hooks = self.seams.hooks.clone();
        tokio::spawn(async move {
            for h in &hooks {
                h.after_commit(&ctx, &change).await;
            }
        });
    }

    /// The hook context of a request.
    pub fn hook_ctx(
        &self,
        org: &str,
        workspace: &str,
        conversation: &str,
        user: &str,
    ) -> HookContext {
        HookContext {
            org: org.to_owned(),
            workspace: workspace.to_owned(),
            conversation: conversation.to_owned(),
            user: user.to_owned(),
        }
    }

    /// Asks the policy provider whether `action` is allowed.
    pub fn policy_check(
        &self,
        org: &str,
        workspace: &str,
        user: &str,
        role: &str,
        action: &str,
    ) -> ApiResult<()> {
        let ctx = PolicyContext {
            org,
            workspace,
            user,
            role,
        };
        match self.seams.policy.check(&ctx, action) {
            None => Ok(()),
            Some(reason) => {
                Err(ApiError::new(protocol::ErrorCode::Forbidden, reason).with_policy(action))
            }
        }
    }

    /// The policies a client is told, after the provider adjusted them.
    pub fn adjust_policies(
        &self,
        org: &str,
        workspace: &str,
        user: &str,
        role: &str,
        policies: Policies,
    ) -> Policies {
        let ctx = PolicyContext {
            org,
            workspace,
            user,
            role,
        };
        self.seams.policy.adjust(&ctx, policies)
    }

    /// The `extensions` entries of discovery.
    pub fn extension_infos(&self, org: &str) -> Vec<ExtensionInfo> {
        let mut out: Vec<ExtensionInfo> = self
            .seams
            .extensions
            .iter()
            .map(|e| ExtensionInfo {
                name: e.name().to_owned(),
                version: e.version(),
                url: Some(format!("{}/v1/ext/{}", self.public_url(org), e.name())),
            })
            .collect();
        if self.seams.keys.enabled() {
            out.push(ExtensionInfo {
                name: "encryption-at-rest".to_owned(),
                version: 1,
                url: None,
            });
        }
        out
    }
}

// ---------------------------------------------------------------- extensions

/// Path roots the core owns; a fixed prefix may not start with one.
pub const RESERVED_ROOTS: &[&str] = &[
    "v1",
    "public",
    ".well-known",
    "oauth",
    "signin",
    "setup",
    "invite",
    "app",
    "reset",
    "signup",
    "healthz",
    "readyz",
    "metrics",
    "static",
    "webauthn",
    "security",
    "m",
    "d",
    "l",
    // The call guest join page (spec 8.6.7) and the two files upstream's
    // browser library loads from the site root.
    "call",
    "mic_encoder_worklet.js",
    "mic_encoder_bg.wasm",
];

/// The longest route extension name. An action name is at most 128 bytes, so
/// this leaves 27 for what follows `ext.{name}.`.
const MAX_EXTENSION_NAME: usize = 96;

fn valid_name(n: &str) -> bool {
    (1..=32).contains(&n.len())
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Words the records and sessions use for something else.
const RESERVED_METHODS: &[&str] = &[
    "password",
    "email_code",
    "passkey",
    "token",
    "link",
    "unknown",
    "authorization_code",
    "refresh_token",
];

/// A method's name is a path segment, a word in the records (32 bytes) and,
/// with `+second_factor` after it, a session's method (40 bytes).
fn validate_redirect_sign_ins(
    methods: &[Arc<dyn RedirectSignIn<dyn Storage>>],
    form_methods: &[String],
) -> Result<(), String> {
    let mut names = std::collections::BTreeSet::new();
    for m in methods {
        let n = m.name();
        let word = |w: &str| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        };
        let letter = n.starts_with(|c: char| c.is_ascii_lowercase());
        if n.len() > 26 || !letter || !n.split('_').all(word) {
            return Err(format!(
                "sign-in method name `{n}` must be words of lower-case letters and digits joined \
                 by `_`, starting with a letter, at most 26 characters"
            ));
        }
        if RESERVED_METHODS.contains(&n) || form_methods.iter().any(|f| f == n) {
            return Err(format!("sign-in method name `{n}` is in use by the server"));
        }
        if !names.insert(n.to_owned()) {
            return Err(format!("sign-in method `{n}` is installed twice"));
        }
    }
    Ok(())
}

/// Domain labels joined by `.`: 1 to 63 lower-case letters, digits and `-`,
/// none starting or ending with `-`.
fn valid_extension_name(n: &str) -> bool {
    n.len() <= MAX_EXTENSION_NAME
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// A record is told apart by its name alone, so no name may be another one
/// followed by `.` and more: the shorter could write as the longer.
fn validate_record_names(
    exts: &[Arc<dyn RouterExt>],
    sources: &[Arc<dyn JobSource<dyn Storage>>],
) -> Result<(), String> {
    let names: Vec<&str> = exts
        .iter()
        .map(|e| e.name())
        .chain(sources.iter().map(|s| s.name()))
        .collect();
    for short in &names {
        let prefix = format!("{short}.");
        if let Some(long) = names.iter().find(|n| n.starts_with(&prefix)) {
            return Err(format!(
                "the names `{short}` and `{long}` overlap: `{short}` could record actions as \
                 `{long}`; rename one"
            ));
        }
    }
    Ok(())
}

/// A job source records actions under `ext.{name}.`, so its name must fit one.
fn validate_job_sources(sources: &[Arc<dyn JobSource<dyn Storage>>]) -> Result<(), String> {
    let bad = |n: &str| !valid_name(&n.replace('_', "-"));
    match sources.iter().map(|s| s.name()).find(|n| bad(n)) {
        Some(n) => Err(format!(
            "job source name `{n}` must start with a lower-case letter and hold at most 32 \
             lower-case letters, digits, `-` and `_`"
        )),
        None => Ok(()),
    }
}

/// Checks names and fixed prefixes. Called at start: a bad extension is a
/// start-up error, not a surprise at request time.
pub fn validate_extensions(exts: &[Arc<dyn RouterExt>]) -> Result<(), String> {
    let mut names = std::collections::BTreeSet::new();
    let mut prefixes = std::collections::BTreeSet::new();
    for e in exts {
        let n = e.name();
        if !valid_extension_name(n) {
            return Err(format!(
                "extension name `{n}` must be reverse-DNS: labels of 1 to 63 lower-case letters, \
                 digits and `-` (not at either end of a label) joined by `.`, starting with a \
                 letter, at most {MAX_EXTENSION_NAME} characters"
            ));
        }
        if !n.contains('.') {
            return Err(format!(
                "extension name `{n}` has no dot: names without a dot are reserved for the core \
                 (protocol section 13); use a name such as `com.example.{n}`"
            ));
        }
        if !names.insert(n.to_owned()) {
            return Err(format!("extension `{n}` is installed twice"));
        }
        for p in e.fixed_prefixes() {
            let ok = p.starts_with('/')
                && p.len() > 1
                && !p.ends_with('/')
                && !p.contains("//")
                && !p.contains(['?', '#', '{', '}', '*']);
            if !ok {
                return Err(format!(
                    "extension `{n}`: prefix `{p}` must start with `/`, have no trailing `/` and no parameters"
                ));
            }
            let root = p.split('/').nth(1).unwrap_or("");
            if RESERVED_ROOTS.contains(&root) {
                return Err(format!(
                    "extension `{n}`: prefix `{p}` collides with a route of the server"
                ));
            }
            if !prefixes.insert(p.clone()) {
                return Err(format!("prefix `{p}` is claimed twice"));
            }
        }
    }
    Ok(())
}

/// Authenticates a request to an extension route (unless the extension is
/// public) and hands the caller to the handler in [`ExtRequest`].
async fn ext_layer(
    State((st, public)): State<(Arc<AppState>, bool)>,
    req: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let ext = match crate::http::Authed::from_request_parts(&mut parts, &st).await {
        Ok(a) => ExtRequest {
            org_id: a.org.org_id,
            principal: Some(a.principal),
        },
        Err(e) if !public => return e.into_response(),
        Err(_) => match crate::http::resolve_org(&st, &parts) {
            Ok(org) => ExtRequest {
                org_id: org.org_id,
                principal: None,
            },
            Err(e) => return e.into_response(),
        },
    };
    parts.extensions.insert(ext);
    next.run(Request::from_parts(parts, body)).await
}

/// The routes of every installed extension.
pub fn ext_routes(st: &Arc<AppState>) -> Router<Arc<AppState>> {
    let mut r = Router::new();
    for e in &st.seams.extensions {
        let wrapped = e.router().layer(axum::middleware::from_fn_with_state(
            (st.clone(), e.public()),
            ext_layer,
        ));
        r = r.nest_service(&format!("/v1/ext/{}", e.name()), wrapped.clone());
        for p in e.fixed_prefixes() {
            r = r.nest_service(&p, wrapped.clone());
        }
    }
    r
}

// ---------------------------------------------------------------- job sources

/// Starts one parked task per job source: it sleeps until the source's next
/// due time or its waker, runs it, and asks again. No tick.
pub(crate) fn start_job_sources(st: &Arc<AppState>) {
    if !st.seams.parts.contains(Part::Delivery) {
        return;
    }
    for src in st.seams.job_sources.clone() {
        let st = st.clone();
        tokio::spawn(async move {
            let waker = src.waker();
            loop {
                let now = st.clock.now_us();
                match src.next_due_us(now) {
                    Some(t) if t <= now => {
                        // The source is not told which organisation it is for
                        // (`next_due_us` has no organisation), so it runs for
                        // each organisation served in turn.
                        for org in st.orgs() {
                            // Whatever the source committed is published like
                            // any other commit: note where each log ended, run,
                            // then hand the new rows to the bus.
                            let before = blocking(&org.storage, |s| {
                                s.list_workspaces()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|w| (w.id.clone(), s.log_head(&w.id).unwrap_or(0)))
                                    .collect::<Vec<_>>()
                            })
                            .await;
                            src.run(&org, now).await;
                            let (bus, org_id) = (st.bus.clone(), org.org_id.clone());
                            blocking(&org.storage, move |s| {
                                for (ws, mut cursor) in before {
                                    while let Ok(rows) = s.events_raw(&ws, cursor, 500) {
                                        let Some(last) = rows.last().map(|r| r.seq) else {
                                            break;
                                        };
                                        crate::state::publish_rows(&*bus, &org_id, &rows);
                                        cursor = last;
                                    }
                                }
                            })
                            .await;
                        }
                        // A source that stays due after running must not
                        // starve the runtime.
                        tokio::task::yield_now().await;
                    }
                    Some(t) => match &waker {
                        Some(w) => {
                            tokio::select! {
                                () = w.notified() => {}
                                () = tokio::time::sleep(std::time::Duration::from_micros(t - now)) => {}
                            }
                        }
                        None => tokio::time::sleep(std::time::Duration::from_micros(t - now)).await,
                    },
                    None => match &waker {
                        Some(w) => w.notified().await,
                        None => std::future::pending::<()>().await,
                    },
                }
            }
        });
    }
}

// -------------------------------------------------------------------- builder

/// A running-to-be server: the assembled state.
pub struct Server {
    state: Arc<AppState>,
}

impl Server {
    /// Starts a builder for `config`. Every seam not replaced uses its
    /// built-in implementation, so `Server::builder(cfg).build()` is the same
    /// server as `AppState::open(cfg)`.
    pub fn builder(config: crate::Config) -> ServerBuilder {
        ServerBuilder {
            config,
            clock: None,
            storage: None,
            blobs: None,
            resolver: None,
            tokens: None,
            bus: None,
            parts: SeamParts::default(),
        }
    }

    pub fn state(&self) -> &Arc<AppState> {
        &self.state
    }

    /// The HTTP router (for tests or to nest it in a larger program).
    pub fn router(&self) -> Router {
        crate::app(self.state.clone())
    }

    /// Serves until the process stops.
    pub async fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        crate::serve(listener, self.state).await
    }

    /// Serves until `shutdown` completes, then drains.
    pub async fn serve_with_shutdown(
        self,
        listener: TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        crate::serve_with_shutdown(listener, self.state, shutdown).await
    }
}

/// The replacements of [`AppState::open_seams`] beyond the traits of
/// [`SeamParts`]: storage, blobs, resolver, token validation and bus.
#[derive(Default)]
pub struct CoreParts {
    pub storage: Option<Arc<dyn Storage>>,
    pub blobs: Option<Arc<dyn BlobStore>>,
    pub resolver: Option<Arc<dyn parla_server_ext::OrgResolver<dyn Storage>>>,
    pub tokens: Option<Arc<dyn TokenValidator>>,
    pub bus: Option<Arc<dyn Bus>>,
    pub seams: SeamParts,
}

pub struct ServerBuilder {
    config: crate::Config,
    clock: Option<Arc<dyn Clock>>,
    storage: Option<Arc<dyn Storage>>,
    blobs: Option<Arc<dyn BlobStore>>,
    resolver: Option<Arc<dyn parla_server_ext::OrgResolver<dyn Storage>>>,
    tokens: Option<Arc<dyn TokenValidator>>,
    bus: Option<Arc<dyn Bus>>,
    parts: SeamParts,
}

impl ServerBuilder {
    /// The time source of timers and limits (tests move it by hand).
    pub fn clock(mut self, c: Arc<dyn Clock>) -> Self {
        self.clock = Some(c);
        self
    }

    /// Serves this storage instead of opening `org.db` in the data
    /// directory. This build's services need the SQLite implementation.
    ///
    /// Its `StoreLimits` are the caller's: set `record_source_address` when
    /// `actions.source_address` is off.
    pub fn storage(mut self, s: Arc<dyn Storage>) -> Self {
        self.storage = Some(s);
        self
    }

    /// Keeps file content in this store instead of the data directory's.
    pub fn blob_store(mut self, b: Arc<dyn BlobStore>) -> Self {
        self.blobs = Some(b);
        self
    }

    /// Maps requests to organisations. The storage and blob store are then
    /// the resolver's business: `storage`, `blob_store`, dev tokens and the
    /// first-owner setup of the data directory are not used. Open each storage
    /// with `record_source_address` matching `actions.source_address`.
    pub fn org_resolver(mut self, r: Arc<dyn parla_server_ext::OrgResolver<dyn Storage>>) -> Self {
        self.resolver = Some(r);
        self
    }

    /// Maps conversations to another storage handle, for conversations shared
    /// between organisations (spec 8.11). The default keeps every
    /// conversation in the organisation's own storage.
    pub fn conversation_home(
        mut self,
        h: Arc<dyn parla_server_ext::ConversationHome<dyn Storage>>,
    ) -> Self {
        self.parts.conversation_home = Some(h);
        self
    }

    pub fn token_validator(mut self, t: Arc<dyn TokenValidator>) -> Self {
        self.tokens = Some(t);
        self
    }

    /// Replaces the in-process bus. The server still attaches its own fan-out
    /// as the sink in this process.
    pub fn bus(mut self, b: Arc<dyn Bus>) -> Self {
        self.bus = Some(b);
        self
    }

    /// Runs only these parts (router groups and background loops); all by
    /// default. A part that is off answers `404` for its routes and starts no
    /// task. Meant for tests and for splitting a process along these lines.
    pub fn parts(mut self, p: Parts) -> Self {
        self.parts.parts = p;
        self
    }

    pub fn authenticator(mut self, a: Arc<dyn Authenticator<dyn Storage>>) -> Self {
        self.parts.authenticator = Some(a);
        self
    }

    /// Adds a sign-in method that redirects the browser (buttons show in the
    /// order added). Its callback is a public [`Self::router_ext`].
    pub fn redirect_sign_in(mut self, r: Arc<dyn RedirectSignIn<dyn Storage>>) -> Self {
        self.parts.redirect_sign_ins.push(r);
        self
    }

    pub fn policy_provider(mut self, p: Arc<dyn PolicyProvider>) -> Self {
        self.parts.policy = Some(p);
        self
    }

    /// Adds a message hook (hooks run in the order added).
    pub fn message_hook(mut self, h: Arc<dyn MessageHook>) -> Self {
        self.parts.hooks.push(h);
        self
    }

    pub fn event_observer(mut self, o: Arc<dyn EventObserver>) -> Self {
        self.parts.observers.push(o);
        self
    }

    pub fn router_ext(mut self, r: Arc<dyn RouterExt>) -> Self {
        self.parts.extensions.push(r);
        self
    }

    pub fn key_provider(mut self, k: Arc<dyn KeyProvider>) -> Self {
        self.parts.keys = Some(k);
        self
    }

    pub fn media_server(mut self, m: Arc<dyn MediaServer>) -> Self {
        self.parts.media = Some(m);
        self
    }

    /// Replaces the in-process presence source (who counts as active).
    pub fn presence_source(mut self, p: Arc<dyn PresenceSource>) -> Self {
        self.parts.presence = Some(p);
        self
    }

    pub fn job_source(mut self, j: Arc<dyn JobSource<dyn Storage>>) -> Self {
        self.parts.job_sources.push(j);
        self
    }

    /// Replaces how the scheduler is woken and finds the next due job.
    pub fn job_schedule(mut self, j: Arc<dyn JobSchedule>) -> Self {
        self.parts.job_schedule = Some(j);
        self
    }

    /// Opens the data directory (or uses the replacements) and assembles the
    /// state. Fails on a bad configuration, an unreadable database, a wrong
    /// master key or an extension that collides with the core.
    pub fn build(self) -> Result<Server, String> {
        let clock = self
            .clock
            .unwrap_or_else(|| Arc::new(crate::store::SystemClock));
        let state = AppState::open_seams(
            self.config,
            clock,
            CoreParts {
                storage: self.storage,
                blobs: self.blobs,
                resolver: self.resolver,
                tokens: self.tokens,
                bus: self.bus,
                seams: self.parts,
            },
        )?;
        // Building the router once refuses a route that overlaps the core's
        // (axum panics on overlap) as a start-up error.
        let probe = state.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::app(probe)))
            .map_err(|_| "an extension route overlaps a route of the server".to_owned())?;
        Ok(Server { state })
    }
}
