//! `FakeBackend`: a [`Backend`] over `FakeProvider`s and a `MemoryStore`,
//! store first then provider, counting provider requests.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use domain::{
    ChatProvider, ClientMsgId, Conversation, ConversationId, EmojiRef, HistoryPage, Member,
    Message, MessageId, MessageTs, PersistOp, ProviderError, ScheduledMessage, SearchQuery, Status,
    UserId, test_support::FakeProvider,
};
use futures::future::BoxFuture;
use settings::WorkspaceKey;
use store::{MemoryStore, Store, StoreError};

use crate::backend::{
    Backend, BackendError, Fetched, ScheduleRequest, SendRequest, StoppedWorkspace, WorkspaceInfo,
};

/// Endpoints that refuse every peer (see [`refuse_peers`]).
static REFUSING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Makes the IPC server at `path` treat every new peer as another user (or
/// stops doing so): a test cannot connect from a foreign account.
pub fn refuse_peers(path: &Path, on: bool) {
    let mut set = REFUSING.lock().unwrap_or_else(|e| e.into_inner());
    if on {
        set.insert(path.to_path_buf());
    } else {
        set.remove(path);
    }
}

pub(crate) fn peers_refused(path: &Path) -> bool {
    REFUSING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
}

pub struct FakeBackend {
    providers: Vec<Arc<FakeProvider>>,
    store: Arc<MemoryStore>,
    sent: Mutex<Vec<(WorkspaceKey, SendRequest)>>,
    /// Answers every send with this error instead of sending.
    send_error: Mutex<Option<BackendError>>,
    /// (client, key) of every keyed send that reached `send`, failed or not:
    /// the app's ledger knows them.
    known_keys: Mutex<Vec<(Arc<str>, Arc<str>)>>,
    /// When set, `send_known` answers this whatever the ledger holds.
    known_override: Mutex<Option<bool>>,
    next_id: AtomicU64,
    /// Provider reads asked for with `remote` set, counted when the backend
    /// method is called: the app enqueues main-thread work there, before the
    /// returned future runs.
    remote_reads: AtomicUsize,
    /// Milliseconds the sync methods block, like the app waiting on its main thread.
    sync_delay_ms: AtomicU64,
    /// Saved workspaces that are not running.
    stopped: Mutex<Vec<StoppedWorkspace>>,
}

impl FakeBackend {
    pub fn new(providers: Vec<Arc<FakeProvider>>) -> Self {
        Self {
            providers,
            store: Arc::new(MemoryStore::default()),
            sent: Mutex::new(Vec::new()),
            send_error: Mutex::new(None),
            known_keys: Mutex::new(Vec::new()),
            known_override: Mutex::new(None),
            next_id: AtomicU64::new(1),
            remote_reads: AtomicUsize::new(0),
            sync_delay_ms: AtomicU64::new(0),
            stopped: Mutex::new(Vec::new()),
        }
    }

    /// Lists `all` as saved workspaces that are not running.
    pub fn set_stopped(&self, all: Vec<StoppedWorkspace>) {
        *self.stopped.lock().expect("stopped lock") = all;
    }

    /// How many provider reads the tools asked for with `remote` set.
    pub fn remote_reads(&self) -> usize {
        self.remote_reads.load(Ordering::Relaxed)
    }

    /// Makes `workspaces` and `web_url` block for `ms`, as the app does.
    pub fn set_sync_delay_ms(&self, ms: u64) {
        self.sync_delay_ms.store(ms, Ordering::Relaxed);
    }

    fn block(&self) {
        let ms = self.sync_delay_ms.load(Ordering::Relaxed);
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }

    /// The local store the reads try first; fill it to simulate a warm cache.
    pub fn store(&self) -> &Arc<MemoryStore> {
        &self.store
    }

    /// Makes every send fail with `e` (`None` stops), as the app's backend
    /// does for a queued, discarded or refused send.
    pub fn fail_sends_with(&self, e: Option<BackendError>) {
        *self.send_error.lock().expect("send_error lock") = e;
    }

    /// Makes `send_known` answer `v` whatever it holds (`None` stops): the
    /// entry the app forgot between the check and the send.
    pub fn override_known(&self, v: Option<bool>) {
        *self.known_override.lock().expect("known_override lock") = v;
    }

    /// Sends that reached a provider, in order.
    pub fn sent(&self) -> Vec<(WorkspaceKey, SendRequest)> {
        self.sent.lock().expect("sent lock").clone()
    }

    fn provider(&self, ws: &WorkspaceKey) -> Result<&FakeProvider, BackendError> {
        self.providers
            .iter()
            .find(|p| p.workspace() == ws)
            .map(|p| &**p)
            .ok_or(BackendError::NotFound)
    }
}

fn store_err(e: StoreError) -> BackendError {
    match e {
        StoreError::Closed => BackendError::Closed,
        other => BackendError::Provider(ProviderError::Other(other.to_string())),
    }
}

fn prov_err(e: ProviderError) -> BackendError {
    BackendError::Provider(e)
}

impl Backend for FakeBackend {
    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        self.block();
        self.providers
            .iter()
            .map(|p| WorkspaceInfo {
                key: p.workspace().clone(),
                name: Arc::from(p.workspace().id.0.as_str()),
                provider_display: Arc::from("Fake"),
                self_user: None,
                caps: p.capabilities().clone(),
                signed_out: false,
            })
            .collect()
    }

    fn stopped_workspaces(&self) -> Vec<StoppedWorkspace> {
        self.stopped.lock().expect("stopped lock").clone()
    }

    fn conversations(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, BackendError>> {
        let ws = ws.clone();
        Box::pin(async move {
            let p = self.provider(&ws)?;
            let cached = self.store.conversations(&ws).await.map_err(store_err)?;
            if !cached.is_empty() {
                return Ok(cached);
            }
            let boot = p.bootstrap().await.map_err(prov_err)?;
            self.store
                .apply(&ws, PersistOp::Conversations(boot.conversations.clone()))
                .await
                .map_err(store_err)?;
            Ok(boot.conversations)
        })
    }

    fn messages(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<HistoryPage>, BackendError>> {
        if remote {
            self.remote_reads.fetch_add(1, Ordering::Relaxed);
        }
        let (ws, c) = (ws.clone(), c.clone());
        Box::pin(async move {
            let p = self.provider(&ws)?;
            let cached = self
                .store
                .messages_before(&ws, &c, before.clone(), limit as usize)
                .await
                .map_err(store_err)?;
            if cached.len() >= limit as usize || !remote {
                let has_more = cached.len() >= limit as usize;
                return Ok(Fetched {
                    value: HistoryPage {
                        messages: cached,
                        has_more,
                        thread_read: None,
                    },
                    provider_calls: 0,
                });
            }
            let mut page = p.history(&c, before, limit).await.map_err(prov_err)?;
            self.store
                .apply(
                    &ws,
                    PersistOp::Messages {
                        conversation: c,
                        messages: page.messages.clone(),
                    },
                )
                .await
                .map_err(store_err)?;
            page.messages.sort_by(|a, b| b.id.ts.cmp(&a.id.ts));
            Ok(Fetched {
                value: page,
                provider_calls: 1,
            })
        })
    }

    fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<HistoryPage>, BackendError>> {
        if remote {
            self.remote_reads.fetch_add(1, Ordering::Relaxed);
        }
        let (ws, c, root) = (ws.clone(), c.clone(), root.clone());
        Box::pin(async move {
            let p = self.provider(&ws)?;
            if after.is_none() {
                let cached = self
                    .store
                    .thread(&ws, &c, &root, limit as usize)
                    .await
                    .map_err(store_err)?;
                let complete = crate::backend::thread_cache_complete(&cached, &root, true, limit);
                if complete {
                    let has_more = cached
                        .first()
                        .is_some_and(|r| r.reply_count as usize + 1 > cached.len());
                    return Ok(Fetched {
                        value: HistoryPage {
                            messages: cached,
                            has_more,
                            thread_read: None,
                        },
                        provider_calls: 0,
                    });
                }
            }
            if !remote {
                let cached = self
                    .store
                    .thread(&ws, &c, &root, limit as usize)
                    .await
                    .map_err(store_err)?;
                let messages = if after.is_none() { cached } else { Vec::new() };
                return Ok(Fetched {
                    value: HistoryPage {
                        messages,
                        has_more: false,
                        thread_read: None,
                    },
                    provider_calls: 0,
                });
            }
            let page = p.replies(&c, &root, after, limit).await.map_err(prov_err)?;
            Ok(Fetched {
                value: page,
                provider_calls: 1,
            })
        })
    }

    fn search(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<Vec<Message>>, BackendError>> {
        let (ws, query) = (ws.clone(), query.to_string());
        Box::pin(async move {
            let p = self.provider(&ws)?;
            let hits = self
                .store
                .search(&ws, &query, limit as usize)
                .await
                .map_err(store_err)?;
            let mut out = Vec::new();
            for h in hits {
                if let Some(m) = self
                    .store
                    .message(&ws, &h.id.conversation, &h.id.ts)
                    .await
                    .map_err(store_err)?
                {
                    out.push(m);
                }
            }
            let mut calls = 0;
            if remote && out.len() < limit as usize && p.capabilities().search {
                let q = SearchQuery {
                    text: Arc::from(query.as_str()),
                    conversations: Vec::new(),
                    authors: Vec::new(),
                    before: None,
                    after: None,
                    has: Vec::new(),
                    sort: domain::SearchSort::Relevant,
                    ..SearchQuery::default()
                };
                let page = p.search_messages(&q, None, limit).await.map_err(prov_err)?;
                calls = 1;
                for hit in page.items {
                    if !out.iter().any(|m| m.id == hit.message.id) {
                        out.push(hit.message);
                    }
                }
                out.truncate(limit as usize);
            }
            Ok(Fetched {
                value: out,
                provider_calls: calls,
            })
        })
    }

    fn member(
        &self,
        ws: &WorkspaceKey,
        id: &UserId,
    ) -> BoxFuture<'_, Result<Option<Member>, BackendError>> {
        let (ws, id) = (ws.clone(), id.clone());
        Box::pin(async move {
            let p = self.provider(&ws)?;
            let cached = self.store.members(&ws).await.map_err(store_err)?;
            if let Some(m) = cached.into_iter().find(|m| m.id == id) {
                return Ok(Some(m));
            }
            // A provider that cannot look users up knows only the cached ones.
            let found = match p.members(std::slice::from_ref(&id)).await {
                Ok(found) => found,
                Err(ProviderError::Unsupported) => Vec::new(),
                Err(e) => return Err(prov_err(e)),
            };
            Ok(found.into_iter().find(|m| m.id == id))
        })
    }

    fn search_members(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Member>, BackendError>> {
        let (ws, q) = (ws.clone(), query.to_lowercase());
        Box::pin(async move {
            self.provider(&ws)?;
            let all = self.store.members(&ws).await.map_err(store_err)?;
            Ok(all
                .into_iter()
                .filter(|m| {
                    m.display_name.to_lowercase().contains(&q)
                        || m.real_name.to_lowercase().contains(&q)
                })
                .take(limit as usize)
                .collect())
        })
    }

    fn scheduled(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<ScheduledMessage>, BackendError>> {
        let ws = ws.clone();
        Box::pin(async move { self.provider(&ws)?.scheduled().await.map_err(prov_err) })
    }

    fn send(
        &self,
        ws: &WorkspaceKey,
        req: SendRequest,
    ) -> BoxFuture<'_, Result<Message, BackendError>> {
        let ws = ws.clone();
        Box::pin(async move {
            let p = self.provider(&ws)?;
            let key = req.idempotency_key.as_ref();
            let is_known = key.is_some_and(|k| {
                self.known_keys
                    .lock()
                    .expect("known_keys lock")
                    .iter()
                    .any(|(c, x)| *c == req.client && x == k)
            });
            // Like the app's backend: a known-only send never enqueues.
            if req.known_only && !is_known {
                return Err(BackendError::KeyForgotten);
            }
            if let Some(k) = &req.idempotency_key {
                self.known_keys
                    .lock()
                    .expect("known_keys lock")
                    .push((req.client.clone(), k.clone()));
            }
            if let Some(e) = self.send_error.lock().expect("send_error lock").clone() {
                return Err(e);
            }
            // Scoped by client, like the app's backend: two clients may pick
            // the same key.
            let id = ClientMsgId(match &req.idempotency_key {
                Some(k) => Arc::from(format!("{}:{k}", req.client)),
                None => Arc::from(format!(
                    "fake-{}",
                    self.next_id.fetch_add(1, Ordering::Relaxed)
                )),
            });
            let msg = match &req.thread {
                Some(root) => {
                    p.reply(&req.conversation, root, &req.text, req.broadcast, id)
                        .await
                }
                None => p.send(&req.conversation, &req.text, None, id).await,
            }
            .map_err(prov_err)?;
            self.sent.lock().expect("sent lock").push((ws, req));
            Ok(msg)
        })
    }

    fn send_known(&self, _ws: &WorkspaceKey, req: &SendRequest) -> BoxFuture<'_, bool> {
        let forced = *self.known_override.lock().expect("known_override lock");
        let known = forced.unwrap_or_else(|| {
            req.idempotency_key.as_ref().is_some_and(|k| {
                self.known_keys
                    .lock()
                    .expect("known_keys lock")
                    .iter()
                    .any(|(c, x)| *c == req.client && x == k)
            })
        });
        Box::pin(async move { known })
    }

    fn schedule(
        &self,
        ws: &WorkspaceKey,
        req: ScheduleRequest,
    ) -> BoxFuture<'_, Result<ScheduledMessage, BackendError>> {
        let ws = ws.clone();
        Box::pin(async move {
            self.provider(&ws)?
                .schedule(&req.conversation, req.thread, &req.text, req.at.as_second())
                .await
                .map_err(prov_err)
        })
    }

    fn react(
        &self,
        ws: &WorkspaceKey,
        id: &MessageId,
        emoji: &EmojiRef,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        let (ws, id, emoji) = (ws.clone(), id.clone(), emoji.clone());
        Box::pin(async move {
            self.provider(&ws)?
                .react(&id, &emoji, true)
                .await
                .map_err(prov_err)
        })
    }

    fn set_status(
        &self,
        ws: &WorkspaceKey,
        status: Option<Status>,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        let ws = ws.clone();
        Box::pin(async move {
            self.provider(&ws)?
                .set_status(status)
                .await
                .map_err(prov_err)
        })
    }

    fn web_url(&self, ws: &WorkspaceKey, id: &MessageId) -> Option<String> {
        self.block();
        self.provider(ws).ok()?.web_url(id)
    }
}
