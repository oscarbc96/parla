//! End-to-end encrypted calls on this server (protocol §9.5.3): the device's
//! call identity key, the routing of the event socket's key frames to the
//! running call, and the key delivery (`domain::CallKeyDelivery`) over the
//! group, key package and commit routes. The server is the MLS delivery
//! service; this module only carries bytes. MLS itself runs in the member
//! engine (`native_call_member`), driven by the call engine.

use std::sync::{Arc, Mutex};

use crate::http::Method;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use domain::{
    CallKeyDelivery, CallKeyEvent, CallRosterDevice, CallSignal, CommitAnswer, CommitsAfter,
    GroupClaim, OutgoingCommit, ProviderError,
};
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use parla_protocol as p;
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;
use tokio::sync::mpsc;
use zeroize::{Zeroize, Zeroizing};

use crate::api::Api;
use crate::runtime::Runtime;
use crate::secrets::SecretStore;

/// Key frames queued for one subscriber at most; past it they are dropped
/// (the engine catches up from the commits route).
const QUEUE: usize = 256;
/// Subscribers at most (one per running call, a few during a rejoin).
const MAX_SUBSCRIBERS: usize = 8;

pub fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    B64.decode(s.trim()).ok()
}

/// The call's roster as the engine takes it.
pub fn roster(call: &p::Call) -> Vec<CallRosterDevice> {
    call.roster
        .iter()
        .map(|r| CallRosterDevice {
            user: r.user.as_str().into(),
            device: r.device.as_str().into(),
            identity_key: r.identity_key.as_deref().and_then(unb64),
        })
        .collect()
}

/// Hands the event socket's key frames (and rosters) to the calls that
/// listen. Shared by the provider and its socket task.
#[derive(Default)]
pub struct KeyRouter {
    subs: Mutex<Vec<mpsc::Sender<(String, CallKeyEvent)>>>,
    /// Webinar signals (roles, audience, hands, Q&A, reactions), per call.
    signals: Mutex<Vec<mpsc::Sender<(String, CallSignal)>>>,
}

impl KeyRouter {
    /// Every key event from now on, tagged with its call id.
    pub fn subscribe(&self) -> mpsc::Receiver<(String, CallKeyEvent)> {
        let (tx, rx) = mpsc::channel(QUEUE);
        if let Ok(mut s) = self.subs.lock() {
            s.retain(|t| !t.is_closed());
            if s.len() >= MAX_SUBSCRIBERS {
                s.remove(0);
            }
            s.push(tx);
        }
        rx
    }

    /// Every webinar signal from now on, tagged with its call id.
    pub fn subscribe_signals(&self) -> mpsc::Receiver<(String, CallSignal)> {
        let (tx, rx) = mpsc::channel(QUEUE);
        if let Ok(mut s) = self.signals.lock() {
            s.retain(|t| !t.is_closed());
            if s.len() >= MAX_SUBSCRIBERS {
                s.remove(0);
            }
            s.push(tx);
        }
        rx
    }

    fn any_signals(&self) -> bool {
        self.signals
            .lock()
            .is_ok_and(|s| s.iter().any(|t| !t.is_closed()))
    }

    fn signal(&self, call: &str, e: CallSignal) {
        let Ok(mut s) = self.signals.lock() else {
            return;
        };
        s.retain(|t| !t.is_closed());
        for t in s.iter() {
            if t.try_send((call.to_owned(), e.clone())).is_err() {
                log::warn!("native calls: a webinar frame was dropped (queue full)");
            }
        }
    }

    fn send(&self, call: &str, e: CallKeyEvent) {
        let Ok(mut s) = self.subs.lock() else {
            return;
        };
        s.retain(|t| !t.is_closed());
        for t in s.iter() {
            if t.try_send((call.to_owned(), e.clone())).is_err() {
                log::warn!("native calls: a key frame was dropped (queue full)");
            }
        }
    }

    fn any(&self) -> bool {
        self.subs
            .lock()
            .is_ok_and(|s| s.iter().any(|t| !t.is_closed()))
    }

    /// A call object arrived (`call_started`, `call_updated`).
    pub fn call(&self, call: &p::Call) {
        if self.any() {
            self.send(&call.id, CallKeyEvent::Roster(roster(call)));
        }
    }

    /// An ephemeral frame (`raw` as received): the key frames and the
    /// webinar frames go to the calls.
    pub fn ephemeral(&self, e: &p::Ephemeral, raw: &str) {
        let (keys, signals) = (self.any(), self.any_signals());
        if !keys && !signals {
            return;
        }
        // The webinar frames are not in the protocol crate's list yet: read
        // them from the frame itself (cheap check first).
        let webinar = match e {
            p::Ephemeral::Unknown(v) => crate::webinar::signal(v),
            p::Ephemeral::CallE2eeKeyPackage { .. }
            | p::Ephemeral::CallE2eeCommit { .. }
            | p::Ephemeral::CallE2eeWelcome { .. }
            | p::Ephemeral::CallState { .. }
            | p::Ephemeral::CallReaction { .. } => None,
            _ if raw.contains("\"call_") => serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .and_then(|v| crate::webinar::signal(&v)),
            _ => None,
        };
        if let Some((call, s)) = webinar {
            if keys && matches!(s, CallSignal::Audience { .. }) {
                // The stage checks its attendees' leaves (webinar E2EE).
                self.send(&call, CallKeyEvent::Audience);
            }
            if signals {
                self.signal(&call, s);
            }
            return;
        }
        if !keys {
            return;
        }
        match e {
            p::Ephemeral::CallE2eeKeyPackage {
                call,
                device,
                user,
                key_package,
                ..
            } => {
                if let Some(kp) = unb64(key_package) {
                    // A webinar's frame carries the device's identity key.
                    let identity_key = serde_json::from_str::<serde_json::Value>(raw)
                        .ok()
                        .and_then(|v| crate::webinar::key_package_identity(&v));
                    self.send(
                        call,
                        CallKeyEvent::KeyPackage {
                            user: user.as_str().into(),
                            device: device.as_str().into(),
                            key_package: kp,
                            identity_key,
                        },
                    );
                }
            }
            p::Ephemeral::CallE2eeCommit {
                call,
                epoch,
                commit,
            } => {
                if let Some(c) = unb64(commit) {
                    self.send(
                        call,
                        CallKeyEvent::Commit {
                            epoch: *epoch,
                            commit: c,
                        },
                    );
                }
            }
            p::Ephemeral::CallE2eeWelcome {
                call,
                epoch,
                welcome,
            } => {
                if let Some(w) = unb64(welcome) {
                    self.send(
                        call,
                        CallKeyEvent::Welcome {
                            epoch: *epoch,
                            welcome: w,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    /// The socket came back: ephemeral frames may have been missed.
    pub fn resync(&self) {
        if self.any() {
            // Every call: the subscriber filters by id, so name none.
            let Ok(mut s) = self.subs.lock() else {
                return;
            };
            s.retain(|t| !t.is_closed());
            for t in s.iter() {
                let _ = t.try_send((String::new(), CallKeyEvent::Resync));
            }
        }
    }
}

/// The key delivery of one call.
pub struct Delivery {
    pub api: Api,
    pub rt: Arc<dyn Runtime>,
    pub call: String,
    pub group_id: Vec<u8>,
    pub events: Mutex<Option<mpsc::Receiver<(String, CallKeyEvent)>>>,
}

#[derive(Serialize)]
struct Group<'a> {
    group_id: &'a str,
}

impl Delivery {
    /// Runs `f` on the provider's runtime (its HTTP pool lives there).
    fn spawn<T: Send + 'static>(
        &self,
        f: impl std::future::Future<Output = Result<T, ProviderError>>
        + crate::send::MaybeSend
        + 'static,
    ) -> BoxFuture<'static, Result<T, ProviderError>> {
        let done = crate::runtime::run_on(&self.rt, f);
        Box::pin(crate::send::sendable(async move {
            done.await
                .unwrap_or_else(|| Err(ProviderError::Other("call keys: task ended".into())))
        }))
    }
}

impl CallKeyDelivery for Delivery {
    fn create_group(&self) -> BoxFuture<'static, Result<GroupClaim, ProviderError>> {
        let (api, path, id) = (
            self.api.clone(),
            p::paths::call_e2ee_group(&self.api.workspace, &self.call),
            b64(&self.group_id),
        );
        self.spawn(async move {
            match api
                .send_json(Method::POST, &path, Some(&Group { group_id: &id }))
                .await
            {
                Ok(_) => Ok(GroupClaim::Created),
                Err((_, Some(409))) => Ok(GroupClaim::Taken { epoch: 0 }),
                Err((e, _)) => Err(e),
            }
        })
    }

    fn send_key_package(&self, kp: Vec<u8>) -> BoxFuture<'static, Result<(), ProviderError>> {
        let (api, path) = (
            self.api.clone(),
            p::paths::call_e2ee_key_packages(&self.api.workspace, &self.call),
        );
        self.spawn(async move {
            let body = p::CallE2eeKeyPackage {
                key_package: b64(&kp),
            };
            api.send_json(Method::POST, &path, Some(&body))
                .await
                .map(|_| ())
                .map_err(|(e, _)| e)
        })
    }

    fn send_commit(
        &self,
        c: OutgoingCommit,
    ) -> BoxFuture<'static, Result<CommitAnswer, ProviderError>> {
        let (api, path) = (
            self.api.clone(),
            p::paths::call_e2ee_commits(&self.api.workspace, &self.call),
        );
        self.spawn(async move {
            let body = p::CallE2eeCommit {
                epoch: c.epoch,
                commit: b64(&c.commit),
                welcome: c.welcome.as_deref().map(b64),
                welcome_to: c.welcome_to.iter().map(|w| w.to_string()).collect(),
            };
            match api.send_json(Method::POST, &path, Some(&body)).await {
                Ok(_) => Ok(CommitAnswer::Accepted),
                Err((_, Some(409))) => Ok(CommitAnswer::Moved { epoch: c.epoch + 1 }),
                Err((e, _)) => Err(e),
            }
        })
    }

    fn commits_after(&self, epoch: u64) -> BoxFuture<'static, Result<CommitsAfter, ProviderError>> {
        let (api, path) = (
            self.api.clone(),
            format!(
                "{}?after={epoch}",
                p::paths::call_e2ee_commits(&self.api.workspace, &self.call)
            ),
        );
        self.spawn(async move {
            match api.send_json(Method::GET, &path, None::<&()>).await {
                Ok(r) => {
                    let page: p::CallE2eeCommits = crate::api::decode(r).await?;
                    let mut out = Vec::with_capacity(page.commits.len());
                    for c in page.commits {
                        let bytes = unb64(&c.commit).ok_or_else(|| {
                            ProviderError::Other("a commit is not base64url".into())
                        })?;
                        out.push((c.epoch, bytes));
                    }
                    Ok(CommitsAfter::Commits(out))
                }
                Err((_, Some(410))) => Ok(CommitsAfter::Gone),
                Err((e, _)) => Err(e),
            }
        })
    }

    /// The webinar's attendees, every page (user ids, `guest:<id>`).
    fn audience(&self) -> BoxFuture<'static, Result<Vec<Arc<str>>, ProviderError>> {
        let (api, call) = (self.api.clone(), self.call.clone());
        self.spawn(async move {
            let mut out: Vec<Arc<str>> = Vec::new();
            let mut cursor: Option<String> = None;
            for _ in 0..crate::webinar::MAX_AUDIENCE_PAGES {
                let path = crate::webinar::attendees_path(
                    &api.workspace,
                    &call,
                    cursor.as_deref(),
                    crate::webinar::ATTENDEES_PAGE,
                );
                let page: domain::CallAttendeePage =
                    api.get::<crate::webinar::Attendees>(&path).await?.into();
                out.extend(page.items.into_iter().map(|a| Arc::from(a.user)));
                match page.next_cursor {
                    Some(c) => cursor = Some(c),
                    None => return Ok(out),
                }
            }
            Ok(out)
        })
    }

    fn events(&self) -> BoxStream<'static, CallKeyEvent> {
        let Some(rx) = self.events.lock().ok().and_then(|mut e| e.take()) else {
            return futures::stream::empty().boxed();
        };
        let call = self.call.clone();
        tokio_stream_from(rx)
            .filter_map(move |(c, e)| {
                let keep = c.is_empty() || c == call;
                async move { keep.then_some(e) }
            })
            .boxed()
    }
}

/// The webinar signals of `call` from `rx`.
pub fn signals_of(
    call: String,
    rx: mpsc::Receiver<(String, CallSignal)>,
) -> BoxStream<'static, CallSignal> {
    tokio_stream_from(rx)
        .filter_map(move |(c, s)| {
            let keep = c == call;
            async move { keep.then_some(s) }
        })
        .boxed()
}

fn tokio_stream_from<T: Send + 'static>(mut rx: mpsc::Receiver<T>) -> BoxStream<'static, T> {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx)).boxed()
}

/// Where this device's call identity key is kept: the account's secret
/// store under its own entry, bound to the device id (a new sign-in is a new
/// device and gets a new key).
pub struct IdentityStore {
    pub secrets: Option<(Arc<dyn SecretStore>, WorkspaceKey)>,
}

#[derive(Serialize, Deserialize)]
struct StoredKey {
    v: u32,
    device: String,
    seed: String,
}

/// The secret store entry of the call key of `ws`.
pub fn key_entry(ws: &WorkspaceKey) -> WorkspaceKey {
    WorkspaceKey::new(ws.provider.0.as_str(), format!("{}#call-identity", ws.id.0))
}

impl IdentityStore {
    /// This device's key: the stored one for `device`, else a new one (kept
    /// when there is a store, and used for this session even when the store
    /// cannot keep it).
    pub async fn load_or_create(&self, device: &str) -> Result<Zeroizing<[u8; 32]>, ProviderError> {
        if let Some((store, ws)) = &self.secrets
            && let Ok(Some(bytes)) = store.load(ws).await
            && let Ok(mut k) = serde_json::from_slice::<StoredKey>(&bytes)
        {
            let seed = (k.v == 1 && k.device == device)
                .then(|| unb64(&k.seed))
                .flatten()
                .map(Zeroizing::new)
                .and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok());
            k.seed.zeroize();
            if let Some(seed) = seed {
                return Ok(Zeroizing::new(seed));
            }
        }
        let key = random_seed()?;
        if let Some((store, ws)) = &self.secrets {
            let mut stored = StoredKey {
                v: 1,
                device: device.to_owned(),
                seed: b64(&*key),
            };
            let json = serde_json::to_vec(&stored).map(Zeroizing::new);
            stored.seed.zeroize();
            let json = json.map_err(|e| ProviderError::Other(e.to_string()))?;
            if store.save(ws, &json).await.is_err() {
                // The key lasts for this session; the next one makes another.
                log::warn!("native calls: the call identity key could not be kept");
            }
        }
        Ok(key)
    }
}

/// 32 random bytes from the operating system: an Ed25519 seed.
fn random_seed() -> Result<Zeroizing<[u8; 32]>, ProviderError> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed).map_err(|e| ProviderError::Other(format!("random: {e}")))?;
    Ok(seed)
}
