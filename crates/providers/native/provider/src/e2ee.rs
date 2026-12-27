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
    GroupClaim, KeyFailure, OutgoingCommit, ProviderError,
};
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use native_call_member::wire;
use native_call_member::{self as member, Input, RequestFailure};
use protocol as p;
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
            | p::Ephemeral::CallE2eeGroupReset { .. }
            | p::Ephemeral::CallState { .. }
            | p::Ephemeral::CallReaction { .. } => None,
            _ if raw.contains("\"call_") => serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .and_then(|v| crate::webinar::signal(&v)),
            _ => None,
        };
        if let Some((call, s)) = webinar {
            if keys && matches!(s, CallSignal::Audience { .. }) {
                // The stage checks its attendees' leaves (encrypted webinars).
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
            p::Ephemeral::CallE2eeGroupReset { call, group_id } => {
                if let Some(g) = unb64(group_id).filter(|g| g.len() == 16) {
                    self.send(call, CallKeyEvent::GroupReset { group_id: g });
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
    pub events: Mutex<Option<mpsc::Receiver<(String, CallKeyEvent)>>>,
}

impl Delivery {
    /// Runs `f` on the provider's runtime (its HTTP pool lives there).
    fn spawn<T: Send + 'static, E: Send + 'static>(
        &self,
        lost: E,
        f: impl std::future::Future<Output = Result<T, E>> + crate::send::MaybeSend + 'static,
    ) -> BoxFuture<'static, Result<T, E>> {
        let done = crate::runtime::run_on(&self.rt, f);
        Box::pin(crate::send::sendable(async move {
            // A task that ended without an answer is a lost request.
            done.await.unwrap_or(Err(lost))
        }))
    }
}

/// The engine's classification of a failed request as the domain's.
fn failure(f: RequestFailure) -> KeyFailure {
    match f {
        RequestFailure::Transient => KeyFailure::Transient,
        RequestFailure::RateLimited { retry_after } => KeyFailure::RateLimited { retry_after },
        RequestFailure::Permanent => KeyFailure::Permanent,
    }
}

/// What the group claim's answer means (`status` 0: no answer).
fn claim_of(status: u16, body: &[u8]) -> Result<GroupClaim, KeyFailure> {
    match wire::claim_result(status, body) {
        Input::GroupClaimed(member::GroupClaim::Created) => Ok(GroupClaim::Created),
        Input::GroupClaimed(member::GroupClaim::Taken { epoch }) => Ok(GroupClaim::Taken { epoch }),
        Input::ClaimFailed(f) => Err(failure(f)),
        _ => Err(KeyFailure::Transient),
    }
}

/// What the answer to a commit post means: the server's epoch on a lost race.
fn commit_of(status: u16, body: &[u8]) -> Result<CommitAnswer, KeyFailure> {
    match wire::commit_result(status, body) {
        Input::CommitAnswer(member::CommitAnswer::Accepted) => Ok(CommitAnswer::Accepted),
        Input::CommitAnswer(member::CommitAnswer::Moved { epoch }) => {
            Ok(CommitAnswer::Moved { epoch })
        }
        Input::CommitFailed(f) => Err(failure(f)),
        _ => Err(KeyFailure::Transient),
    }
}

/// What the answer to the commits fetch means.
fn commits_of(status: u16, body: &[u8]) -> Result<CommitsAfter, KeyFailure> {
    match wire::fetch_result(status, body) {
        Input::Commits(member::CommitsAfter::Commits(c)) => Ok(CommitsAfter::Commits(c)),
        Input::Commits(member::CommitsAfter::Page { group_id, commits }) => {
            Ok(CommitsAfter::Page { group_id, commits })
        }
        Input::Commits(member::CommitsAfter::Gone) => Ok(CommitsAfter::Gone),
        Input::FetchFailed(f) => Err(failure(f)),
        _ => Err(KeyFailure::Transient),
    }
}

impl CallKeyDelivery for Delivery {
    fn create_group(
        &self,
        group_id: Vec<u8>,
        replaces: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GroupClaim, KeyFailure>> {
        let (api, path) = (
            self.api.clone(),
            p::paths::call_e2ee_group(&self.api.workspace, &self.call),
        );
        self.spawn(KeyFailure::Transient, async move {
            let body = wire::group_body(&group_id, replaces.as_deref());
            let (status, answer) = api.send_raw(Method::POST, &path, Some(&body)).await;
            claim_of(status, &answer)
        })
    }

    fn send_key_package(&self, kp: Vec<u8>) -> BoxFuture<'static, Result<(), KeyFailure>> {
        let (api, path) = (
            self.api.clone(),
            p::paths::call_e2ee_key_packages(&self.api.workspace, &self.call),
        );
        self.spawn(KeyFailure::Transient, async move {
            let body = p::CallE2eeKeyPackage {
                key_package: b64(&kp),
            };
            let (status, answer) = api.send_raw(Method::POST, &path, Some(&body)).await;
            match wire::key_package_result(status, &answer) {
                None => Ok(()),
                Some(Input::KeyPackageFailed(f)) => Err(failure(f)),
                Some(_) => Err(KeyFailure::Transient),
            }
        })
    }

    fn send_commit(
        &self,
        c: OutgoingCommit,
    ) -> BoxFuture<'static, Result<CommitAnswer, KeyFailure>> {
        let (api, path) = (
            self.api.clone(),
            p::paths::call_e2ee_commits(&self.api.workspace, &self.call),
        );
        self.spawn(KeyFailure::Transient, async move {
            let body = p::CallE2eeCommit {
                epoch: c.epoch,
                commit: b64(&c.commit),
                welcome: c.welcome.as_deref().map(b64),
                welcome_to: c.welcome_to.iter().map(|w| w.to_string()).collect(),
            };
            let (status, answer) = api.send_raw(Method::POST, &path, Some(&body)).await;
            commit_of(status, &answer)
        })
    }

    fn commits_after(&self, epoch: u64) -> BoxFuture<'static, Result<CommitsAfter, KeyFailure>> {
        let (api, path) = (
            self.api.clone(),
            format!(
                "{}?after={epoch}",
                p::paths::call_e2ee_commits(&self.api.workspace, &self.call)
            ),
        );
        self.spawn(KeyFailure::Transient, async move {
            let (status, body) = api.send_raw(Method::GET, &path, None::<&()>).await;
            commits_of(status, &body)
        })
    }

    /// The webinar's attendees, every page (user ids, `guest:<id>`).
    fn audience(&self) -> BoxFuture<'static, Result<Vec<Arc<str>>, ProviderError>> {
        let (api, call) = (self.api.clone(), self.call.clone());
        self.spawn(
            ProviderError::Other("call keys: task ended".into()),
            async move {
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
            },
        )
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
    /// when there is a store; a store that cannot keep it fails the join, as a
    /// new key at each start would meet the server's 409).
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
            store.save(ws, &json).await.map_err(ProviderError::Other)?;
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

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use crate::auth::{Credentials, Tokens};
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn delivery(s: &MockServer) -> Delivery {
        let creds = Arc::new(Credentials::new(
            Tokens {
                access: "a".repeat(32),
                refresh: None,
                expires_in: None,
                device_id: None,
                user_id: None,
            },
            None,
            None,
        ));
        Delivery {
            api: Api::new(crate::http::Client::new(), &s.uri(), creds, "w1".into()),
            rt: Arc::new(crate::desktop::CurrentRuntime),
            call: "ca_1".into(),
            events: Mutex::new(None),
        }
    }

    fn refusal(status: u16, detail: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(status).set_body_json(
            json!({ "error": { "code": "conflict", "message": "x", "detail": detail } }),
        )
    }

    fn commit(epoch: u64) -> OutgoingCommit {
        OutgoingCommit {
            epoch,
            commit: vec![1],
            welcome: None,
            welcome_to: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_taken_claim_carries_the_servers_epoch() {
        let s = MockServer::start().await;
        let group = p::paths::call_e2ee_group("w1", "ca_1");
        Mock::given(method("POST"))
            .and(path(group))
            .respond_with(refusal(409, json!({ "epoch": 6 })))
            .mount(&s)
            .await;
        let got = delivery(&s).create_group(vec![1; 16], None).await;
        assert_eq!(got, Ok(GroupClaim::Taken { epoch: 6 }));
    }

    #[tokio::test]
    async fn a_reset_claim_posts_replaces() {
        let s = MockServer::start().await;
        let group = p::paths::call_e2ee_group("w1", "ca_1");
        Mock::given(method("POST"))
            .and(path(group))
            .and(wiremock::matchers::body_json(
                json!({ "group_id": b64(&[2; 16]), "replaces": b64(&[1; 16]) }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&s)
            .await;
        let d = delivery(&s);
        let got = d.create_group(vec![2; 16], Some(vec![1; 16])).await;
        assert_eq!(got, Ok(GroupClaim::Created));
    }

    #[tokio::test]
    async fn a_refused_reset_claim_is_taken() {
        let s = MockServer::start().await;
        let group = p::paths::call_e2ee_group("w1", "ca_1");
        Mock::given(method("POST"))
            .and(path(group))
            .respond_with(refusal(409, json!({ "epoch": 4 })))
            .mount(&s)
            .await;
        let d = delivery(&s);
        let got = d.create_group(vec![2; 16], Some(vec![1; 16])).await;
        assert_eq!(got, Ok(GroupClaim::Taken { epoch: 4 }));
    }

    #[tokio::test]
    async fn the_first_claim_leaves_replaces_off_the_wire() {
        let s = MockServer::start().await;
        let group = p::paths::call_e2ee_group("w1", "ca_1");
        Mock::given(method("POST"))
            .and(path(group))
            .and(wiremock::matchers::body_json(
                json!({ "group_id": b64(&[1; 16]) }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&s)
            .await;
        let got = delivery(&s).create_group(vec![1; 16], None).await;
        assert_eq!(got, Ok(GroupClaim::Created));
    }

    #[test]
    fn the_router_hands_a_group_reset_to_the_call() {
        let router = KeyRouter::default();
        let mut rx = router.subscribe();
        let raw = json!({ "type": "call_e2ee_group", "call": "ca_1", "group_id": b64(&[5; 16]) })
            .to_string();
        let frame: p::Ephemeral = serde_json::from_str(&raw).unwrap();
        router.ephemeral(&frame, &raw);
        assert_eq!(
            rx.try_recv().unwrap(),
            (
                "ca_1".to_owned(),
                CallKeyEvent::GroupReset {
                    group_id: vec![5; 16]
                }
            )
        );
        // An id that is not sixteen bytes is dropped.
        let raw = json!({ "type": "call_e2ee_group", "call": "ca_1", "group_id": b64(&[5; 4]) })
            .to_string();
        let frame: p::Ephemeral = serde_json::from_str(&raw).unwrap();
        router.ephemeral(&frame, &raw);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_lost_commit_race_carries_the_servers_epoch() {
        let s = MockServer::start().await;
        let commits = p::paths::call_e2ee_commits("w1", "ca_1");
        Mock::given(method("POST"))
            .and(path(commits))
            .respond_with(refusal(409, json!({ "epoch": 9 })))
            .mount(&s)
            .await;
        // Not the epoch the commit was made in plus one: the group may have moved further.
        let got = delivery(&s).send_commit(commit(3)).await;
        assert_eq!(got, Ok(CommitAnswer::Moved { epoch: 9 }));
    }

    #[tokio::test]
    async fn refusals_are_typed_not_collapsed() {
        let s = MockServer::start().await;
        let group = p::paths::call_e2ee_group("w1", "ca_1");
        let kps = p::paths::call_e2ee_key_packages("w1", "ca_1");
        let commits = p::paths::call_e2ee_commits("w1", "ca_1");
        // A conflict with no epoch is the call having no group: for good.
        Mock::given(method("POST"))
            .and(path(group))
            .respond_with(refusal(409, json!({})))
            .mount(&s)
            .await;
        Mock::given(method("POST"))
            .and(path(kps))
            .respond_with(ResponseTemplate::new(503))
            .mount(&s)
            .await;
        Mock::given(method("POST"))
            .and(path(commits))
            .respond_with(refusal(429, json!({ "retry_after_s": 5 })))
            .mount(&s)
            .await;
        let d = delivery(&s);
        assert_eq!(
            d.create_group(vec![1; 16], None).await,
            Err(KeyFailure::Permanent)
        );
        assert_eq!(
            d.send_key_package(vec![1]).await,
            Err(KeyFailure::Transient)
        );
        assert_eq!(
            d.send_commit(commit(0)).await,
            Err(KeyFailure::RateLimited {
                retry_after: Duration::from_secs(5)
            })
        );
    }

    #[tokio::test]
    async fn commits_after_reads_a_page_and_a_gone() {
        let s = MockServer::start().await;
        let commits = p::paths::call_e2ee_commits("w1", "ca_1");
        Mock::given(method("GET"))
            .and(path(commits.clone()))
            .and(query_param("after", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "commits": [{ "epoch": 2, "commit": "AQID" }] })),
            )
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path(commits))
            .and(query_param("after", "0"))
            .respond_with(ResponseTemplate::new(410))
            .mount(&s)
            .await;
        let d = delivery(&s);
        assert_eq!(
            d.commits_after(2).await,
            Ok(CommitsAfter::Commits(vec![(2, vec![1, 2, 3])]))
        );
        assert_eq!(d.commits_after(0).await, Ok(CommitsAfter::Gone));
    }

    #[tokio::test]
    async fn a_page_that_names_the_group_carries_its_id() {
        let s = MockServer::start().await;
        let commits = p::paths::call_e2ee_commits("w1", "ca_1");
        Mock::given(method("GET"))
            .and(path(commits))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "commits": [], "group_id": b64(&[7; 16]) })),
            )
            .mount(&s)
            .await;
        assert_eq!(
            delivery(&s).commits_after(0).await,
            Ok(CommitsAfter::Page {
                group_id: vec![7; 16],
                commits: vec![]
            })
        );
    }
}
