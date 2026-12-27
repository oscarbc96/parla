use std::sync::{Arc, Mutex};
use std::time::Duration;

use web_time::Instant;

use domain::{
    AroundPage, Bootstrap, Capabilities, ChatProvider, ClientMsgId, Conversation,
    ConversationCounts, ConversationId, EmojiRef, FileHit, FileId, HistoryPage, Member, Message,
    MessageHit, MessageId, MessageTs, Page, Pin, ProviderError, ProviderEvent, RemoteUrl, Upload,
    UserId,
};
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use protocol as p;
use settings::WorkspaceKey;

use crate::api::Api;
use crate::auth::{Credentials, Tokens};
use crate::ext::split_outgoing;
use crate::map;
use crate::permalink::Permalinks;
use crate::realtime::{self, Cursor, SharedCursor};
use crate::runtime::Transport;

/// Most pages one list call follows.
const MAX_PAGES: usize = 10;

pub struct NativeProvider {
    ws: WorkspaceKey,
    caps: Capabilities,
    api: Api,
    transport: Transport,
    events_base: String,
    keepalive: Duration,
    creds: Arc<Credentials>,
    rediscover: realtime::Rediscover,
    cursor: SharedCursor,
    watch: Arc<realtime::Watch>,
    activity: Arc<realtime::Activity>,
    permalinks: Arc<Permalinks>,
    web_origin: Option<String>,
    /// The bootstrap read at start for the effective capabilities; the first
    /// `bootstrap()` call takes it instead of asking again, if it is fresh.
    prefetched: Mutex<Option<(Instant, p::Bootstrap)>>,
    /// This user's id, from the last bootstrap (the relay's identity of them).
    self_id: Mutex<String>,
    /// When the last call flag change went out: the server drops a change
    /// within half a second of the previous one without a signal, so the
    /// next waits out the rest (and changes go out one at a time).
    state_put: tokio::sync::Mutex<Option<Instant>>,
    /// This device in encrypted calls.
    calls: CallIdentity,
    /// The registered call identity key, once known.
    call_key: tokio::sync::Mutex<Option<zeroize::Zeroizing<[u8; 32]>>>,
    /// Key frames of the event socket, for the running call.
    keys: Arc<crate::e2ee::KeyRouter>,
}

/// Who this device is in encrypted calls (§9.5.3) and where its key lives.
pub struct CallIdentity {
    pub user_id: String,
    pub device_id: String,
    /// The group context binding: discovery's `organisation.id` and
    /// `api_url` (the server's public address).
    pub org_id: String,
    pub server_url: String,
    pub keys: crate::e2ee::IdentityStore,
}

/// The server's minimum gap between two flag changes of one person, plus a
/// margin for the clocks.
const STATE_GAP: Duration = Duration::from_millis(550);

/// How long a start-time bootstrap stays usable for the first `bootstrap()`.
const PREFETCH_TTL: Duration = Duration::from_secs(60);

/// Everything `NativeProvider::new` needs besides the account.
pub struct Connection {
    pub api: Api,
    pub events_base: String,
    pub keepalive: Duration,
    pub creds: Arc<Credentials>,
    pub rediscover: realtime::Rediscover,
    pub capabilities: Capabilities,
    /// Discovery's permalink template (`.../m/{uuid}`), when it has one.
    pub permalink: Option<String>,
    /// Discovery's `web_url`.
    pub web_origin: Option<String>,
    /// The bootstrap the capabilities were taken from, kept for a moment.
    pub bootstrap: Option<p::Bootstrap>,
    pub calls: CallIdentity,
}

impl NativeProvider {
    /// A provider on the desktop transport (tokio and tokio-tungstenite).
    #[cfg(feature = "desktop")]
    pub fn new(ws: WorkspaceKey, c: Connection, rt: tokio::runtime::Handle) -> NativeProvider {
        NativeProvider::with_transport(ws, c, Transport::desktop(rt))
    }

    /// A provider on `transport` (the web build brings its own).
    pub fn with_transport(ws: WorkspaceKey, c: Connection, transport: Transport) -> NativeProvider {
        NativeProvider {
            ws,
            caps: c.capabilities,
            api: c.api,
            transport,
            events_base: c.events_base,
            keepalive: c.keepalive,
            creds: c.creds,
            rediscover: c.rediscover,
            cursor: Arc::new(Mutex::new(Cursor::default())),
            watch: Arc::new(realtime::Watch::default()),
            activity: Arc::new(realtime::Activity::default()),
            permalinks: Arc::new(Permalinks::new(c.permalink)),
            web_origin: c.web_origin,
            self_id: Mutex::new(
                c.bootstrap
                    .as_ref()
                    .map(|b| b.self_id.clone())
                    .unwrap_or_default(),
            ),
            prefetched: Mutex::new(c.bootstrap.map(|b| (Instant::now(), b))),
            state_put: tokio::sync::Mutex::new(None),
            calls: c.calls,
            call_key: tokio::sync::Mutex::new(None),
            keys: Arc::default(),
        }
    }

    /// Webinars are offered (`call_webinars`), else `Unsupported`.
    fn webinars(&self) -> Result<(), ProviderError> {
        if self.caps.call_webinars {
            Ok(())
        } else {
            Err(ProviderError::Unsupported)
        }
    }

    /// `PUT /calls/{id}/state`, one change at a time and never within the
    /// server's half second of the previous one; `Ok(true)` on a `409`.
    async fn put_state(&self, call: &str, body: &p::PutCallState) -> Result<bool, ProviderError> {
        let mut last = self.state_put.lock().await;
        if let Some(at) = *last {
            let ready = at + STATE_GAP;
            if let Some(wait) = ready.checked_duration_since(Instant::now()) {
                self.transport.rt.sleep(wait).await;
            }
        }
        *last = Some(Instant::now());
        self.api
            .put_json_or_conflict(&p::paths::call_state(self.w(), call), body)
            .await
    }

    /// Starts (with `webinar`) or joins the conversation's call for the
    /// relay, encrypted (D§11.4). A webinar's join carries this person's
    /// role and the call's signals.
    async fn relay_join_for(
        &self,
        c: &ConversationId,
        webinar: Option<domain::WebinarStart>,
    ) -> Result<domain::RelayCallJoin, ProviderError> {
        if !self.capabilities().relay_calls {
            return Err(ProviderError::Unsupported);
        }
        // No unencrypted relay calls (D§11.4).
        let unsupported = || {
            ProviderError::Localized(i18n::LocalizedText::new(
                "native",
                "error-calls-not-encrypted",
            ))
        };
        if !self.capabilities().call_e2ee {
            return Err(unsupported());
        }
        let device_key = self.call_key().await?;
        // Listen before joining: the frames of the group may follow at once.
        let events = self.keys.subscribe();
        let signals = self
            .capabilities()
            .call_webinars
            .then(|| self.keys.subscribe_signals());
        let call = p::StartCall {
            name: webinar.as_ref().and_then(|w| w.name.clone()),
            e2ee: Some(p::CallE2eeJoin {
                suite: p::CALL_E2EE_SUITE.to_owned(),
                ..p::CallE2eeJoin::default()
            }),
            ..p::StartCall::default()
        };
        let body = crate::webinar::StartBody {
            call: &call,
            webinar: webinar.as_ref().map(Into::into),
        };
        let answer: serde_json::Value = self
            .api
            .post(&p::paths::start_call(self.w(), &c.0), &body)
            .await?;
        let (r, kind, role) = crate::webinar::start_answer(answer).map_err(ProviderError::Other)?;
        let e = r
            .join
            .e2ee
            .as_ref()
            .filter(|e| e.suite == p::CALL_E2EE_SUITE)
            .ok_or_else(unsupported)?;
        let group_id = crate::e2ee::unb64(&e.group_id)
            .filter(|g| g.len() == 16)
            .ok_or_else(|| ProviderError::Other("the call's group id is malformed".into()))?;
        let known = self.self_id.lock().map(|m| m.clone()).unwrap_or_default();
        let me = if known.is_empty() {
            let b: p::Bootstrap = self.api.get(&p::paths::bootstrap(self.w())).await?;
            if let Ok(mut m) = self.self_id.lock() {
                m.clone_from(&b.self_id);
            }
            b.self_id
        } else {
            known
        };
        let mut join = map::relay_join(&r.call.id, &me, &r.join)
            .ok_or_else(|| ProviderError::Other("the call has no usable relay address".into()))?;
        let is_webinar = kind.is_webinar();
        if is_webinar {
            join.role = role;
            join.signals = signals.map(|rx| {
                let who = crate::signals::Follower {
                    call: r.call.id.clone(),
                    me: me.clone(),
                    read: crate::webinar::read_role(&self.api, &self.transport.rt, &r.call.id, &me),
                    rt: self.transport.rt.clone(),
                };
                domain::CallSignals(crate::signals::signals_of(who, rx))
            });
        }
        join.e2ee = Some(domain::CallE2eeJoin {
            group_id,
            epoch: e.epoch,
            org_id: self.calls.org_id.as_str().into(),
            server_url: self.calls.server_url.as_str().into(),
            user_id: me.as_str().into(),
            device_id: self.calls.device_id.as_str().into(),
            device_key,
            roster: crate::e2ee::roster(&r.call),
            pins: Vec::new(),
            delivery: Arc::new(crate::e2ee::Delivery {
                api: self.api.clone(),
                rt: self.transport.rt.clone(),
                call: r.call.id.clone(),
                events: Mutex::new(Some(events)),
            }),
            webinar: is_webinar.then_some(role),
        });
        Ok(join)
    }

    /// This device's call identity key, registered with the server once
    /// (`PUT /v1/devices/current/call-identity`). A server that already has
    /// another key for this device (`409`) refuses encrypted calls until a
    /// new sign-in.
    async fn call_key(&self) -> Result<zeroize::Zeroizing<[u8; 32]>, ProviderError> {
        let mut known = self.call_key.lock().await;
        if let Some(k) = known.as_ref() {
            return Ok(k.clone());
        }
        let seed = self
            .calls
            .keys
            .load_or_create(&self.calls.device_id)
            .await?;
        let public = call_crypto::DeviceKey::from_private_bytes(&seed)
            .map_err(|e| ProviderError::Other(e.to_string()))?
            .public_key();
        let body = serde_json::json!({ "public_key": crate::e2ee::b64(&public) });
        match self
            .api
            .send_json(
                crate::http::Method::PUT,
                p::paths::CALL_IDENTITY,
                Some(&body),
            )
            .await
        {
            Ok(_) => {}
            Err((_, Some(409))) => {
                return Err(ProviderError::Localized(i18n::LocalizedText::new(
                    "native",
                    "error-call-key-changed",
                )));
            }
            Err((e, _)) => return Err(e),
        }
        *known = Some(seed.clone());
        Ok(seed)
    }

    /// Maps a message and remembers its permalink id.
    fn msg(&self, m: p::Message) -> Message {
        self.permalinks.note(&m);
        map::message(m)
    }

    /// Every item of a list, following `next_cursor` for at most `MAX_PAGES`
    /// pages. `path` already carries its query string.
    async fn all<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<Vec<T>, ProviderError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let at = match &cursor {
                Some(c) => format!("{path}&cursor={}", p::encode_component(c)),
                None => path.to_owned(),
            };
            let page: p::Page<T> = self.api.get(&at).await?;
            out.extend(page.items);
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        Ok(out)
    }

    /// The time zone of the signed-in user (UTC when it is not known), for
    /// reading reminder phrases such as "tomorrow at 09:00".
    async fn own_zone(&self) -> jiff::tz::TimeZone {
        let zone = async {
            let session: p::Session = self.api.get(p::paths::SESSION).await.ok()?;
            let path = format!(
                "{}?ids={}",
                p::paths::members(self.w()),
                p::encode_component(&session.user.id)
            );
            let page: p::Page<p::Member> = self.api.get(&path).await.ok()?;
            let tz = page.items.into_iter().next()?.tz?;
            jiff::tz::TimeZone::get(&tz).ok()
        };
        zone.await.unwrap_or(jiff::tz::TimeZone::UTC)
    }

    fn w(&self) -> &str {
        &self.api.workspace
    }

    async fn history_page(
        &self,
        c: &ConversationId,
        q: p::HistoryQuery,
    ) -> Result<HistoryPage, ProviderError> {
        let path = format!("{}?{}", p::paths::messages(self.w(), &c.0), q.to_query());
        let page: p::HistoryPage = self.api.get(&path).await?;
        Ok(HistoryPage {
            messages: page.messages.into_iter().map(|m| self.msg(m)).collect(),
            has_more: page.has_more,
            thread_read: None,
        })
    }

    async fn post(
        &self,
        c: &ConversationId,
        text: &str,
        thread_root: Option<u64>,
        broadcast: bool,
        id: ClientMsgId,
    ) -> Result<Message, ProviderError> {
        let (content, text) = split_outgoing(text);
        let body = p::PostMessage {
            content,
            text,
            thread_root,
            broadcast,
            files: Vec::new(),
            client_msg_id: Some(id.0.to_string()),
        };
        let m: p::Message = self
            .api
            .post(&p::paths::messages(self.w(), &c.0), &body)
            .await?;
        Ok(self.msg(m))
    }

    /// The tokens now in use: after a refresh they differ from the ones the
    /// account started with (see `NativeAccount::on_tokens`).
    pub fn tokens(&self) -> Tokens {
        self.creds.tokens()
    }

    /// Whether the tokens renewed last could not be saved (see
    /// `NativeAccount::on_tokens`); the session keeps working on them.
    pub fn tokens_unsaved(&self) -> bool {
        self.creds.persist_failed()
    }

    /// Tells the conversation the user is typing. The `ChatProvider` trait has
    /// no hook for it yet, so callers reach it through the concrete type.
    pub async fn send_typing(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
    ) -> Result<(), ProviderError> {
        let thread_root = thread.map(micros).transpose()?;
        self.api
            .post_empty(
                &p::paths::typing(self.w(), &c.0),
                &p::TypingRequest { thread_root },
            )
            .await
    }
}

fn bad_ts() -> ProviderError {
    ProviderError::Other("timestamp is not from this server".into())
}

fn micros(ts: &MessageTs) -> Result<u64, ProviderError> {
    map::micros_from_ts(ts).ok_or_else(bad_ts)
}

impl ChatProvider for NativeProvider {
    fn workspace(&self) -> &WorkspaceKey {
        &self.ws
    }

    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn bootstrap(&self) -> BoxFuture<'_, Result<Bootstrap, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let fresh = self
                .prefetched
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .filter(|(at, _)| at.elapsed() < PREFETCH_TTL)
                .map(|(_, b)| b);
            let b: p::Bootstrap = match fresh {
                Some(b) => b,
                None => self.api.get(&p::paths::bootstrap(self.w())).await?,
            };
            if let Ok(mut c) = self.cursor.lock() {
                c.adopt_snapshot(&b.epoch, b.seq);
            }
            if let Ok(mut me) = self.self_id.lock() {
                me.clone_from(&b.self_id);
            }
            let members: Vec<_> = b.members.into_iter().map(map::member).collect();
            let mut conversations: Vec<_> =
                b.conversations.into_iter().map(map::conversation).collect();
            map::fill_participants(&mut conversations, &members);
            Ok(Bootstrap {
                self_user: UserId(b.self_id.as_str().into()),
                workspace_name: b.workspace.name.as_str().into(),
                conversations,
                members,
            })
        }))
    }

    fn history(
        &self,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let q = p::HistoryQuery {
                before: before.as_ref().map(micros).transpose()?,
                limit: Some(limit),
                ..Default::default()
            };
            self.history_page(&c, q).await
        }))
    }

    fn history_between(
        &self,
        c: &ConversationId,
        after: MessageTs,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let q = p::HistoryQuery {
                before: before.as_ref().map(micros).transpose()?,
                after: Some(micros(&after)?),
                limit: Some(limit),
                ..Default::default()
            };
            self.history_page(&c, q).await
        }))
    }

    fn history_around(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
        limit: u32,
    ) -> BoxFuture<'_, Result<AroundPage, ProviderError>> {
        let (c, ts) = (c.clone(), ts.clone());
        Box::pin(crate::send::sendable(async move {
            let q = p::HistoryQuery {
                around: Some(micros(&ts)?),
                limit: Some(limit),
                ..Default::default()
            };
            let path = format!("{}?{}", p::paths::messages(self.w(), &c.0), q.to_query());
            let page: p::AroundPage = self.api.get(&path).await?;
            // The server answers newest first; the trait wants ascending.
            let mut messages: Vec<Message> =
                page.messages.into_iter().map(|m| self.msg(m)).collect();
            messages.sort_by(|a, b| a.id.ts.cmp(&b.id.ts));
            Ok(AroundPage {
                messages,
                has_more_before: page.has_more_before,
                has_more_after: page.has_more_after,
            })
        }))
    }

    fn send(
        &self,
        c: &ConversationId,
        text: &str,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let (c, text) = (c.clone(), text.to_owned());
        Box::pin(crate::send::sendable(async move {
            let root = thread.as_ref().map(micros).transpose()?;
            self.post(&c, &text, root, false, id).await
        }))
    }

    fn reply(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        text: &str,
        broadcast: bool,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let (c, root, text) = (c.clone(), root.clone(), text.to_owned());
        Box::pin(crate::send::sendable(async move {
            self.post(&c, &text, Some(micros(&root)?), broadcast, id)
                .await
        }))
    }

    fn replies(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let (c, root) = (c.clone(), root.clone());
        Box::pin(crate::send::sendable(async move {
            let mut path = p::paths::thread(self.w(), &c.0, micros(&root)?);
            path.push_str(&format!("?limit={limit}"));
            if let Some(a) = after.as_ref() {
                path.push_str(&format!("&after={}", micros(a)?));
            }
            let page: p::HistoryPage = self.api.get(&path).await?;
            Ok(HistoryPage {
                messages: page.messages.into_iter().map(|m| self.msg(m)).collect(),
                has_more: page.has_more,
                thread_read: None,
            })
        }))
    }

    fn edit(&self, id: &MessageId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, text) = (id.clone(), text.to_owned());
        Box::pin(crate::send::sendable(async move {
            let (content, text) = split_outgoing(&text);
            let path = p::paths::message(self.w(), &id.conversation.0, micros(&id.ts)?);
            let _: p::Message = self
                .api
                .patch(&path, &p::EditMessage { content, text })
                .await?;
            Ok(())
        }))
    }

    fn remove_member(
        &self,
        c: &ConversationId,
        user: &UserId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, user) = (c.clone(), user.clone());
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::conversation_member(self.w(), &c.0, &user.0);
            self.api.delete(&path).await
        }))
    }

    fn delete(&self, id: &MessageId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::message(self.w(), &id.conversation.0, micros(&id.ts)?);
            self.api.delete(&path).await
        }))
    }

    fn delete_file(&self, file: &FileId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let file = file.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::file(self.w(), &file.0);
            self.api.delete(&path).await
        }))
    }

    fn message(&self, id: &MessageId) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let id = id.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::message(self.w(), &id.conversation.0, micros(&id.ts)?);
            let m: p::Message = self.api.get(&path).await?;
            Ok(self.msg(m))
        }))
    }

    fn mark_read(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, ts) = (c.clone(), ts.clone());
        Box::pin(crate::send::sendable(async move {
            self.api
                .post_empty(
                    &p::paths::read(self.w(), &c.0),
                    &p::MarkRead { ts: micros(&ts)? },
                )
                .await
        }))
    }

    fn counts(&self) -> BoxFuture<'_, Result<Vec<ConversationCounts>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let entries: Vec<p::CountsEntry> = self.api.get(&p::paths::counts(self.w())).await?;
            Ok(entries.iter().map(map::counts_entry).collect())
        }))
    }

    fn open_direct(&self, user: &UserId) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let user = user.clone();
        Box::pin(crate::send::sendable(async move {
            let body = p::OpenDirect {
                user_ids: vec![user.0.to_string()],
            };
            let c: p::Conversation = self.api.post(&p::paths::direct(self.w()), &body).await?;
            Ok(map::conversation(c))
        }))
    }

    fn open_group(&self, users: &[UserId]) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let body = p::OpenDirect {
            user_ids: users.iter().map(|u| u.0.to_string()).collect(),
        };
        Box::pin(crate::send::sendable(async move {
            let c: p::Conversation = self.api.post(&p::paths::direct(self.w()), &body).await?;
            Ok(map::conversation(c))
        }))
    }

    fn close_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let body = p::ConversationPrefs {
                is_open: Some(false),
                ..Default::default()
            };
            self.api
                .put_json(&p::paths::conversation_prefs(self.w(), &c.0), &body)
                .await
        }))
    }

    fn events(&self) -> BoxStream<'static, ProviderEvent> {
        realtime::stream(realtime::Cfg {
            transport: self.transport.clone(),
            watch: self.watch.clone(),
            activity: self.activity.clone(),
            events_base: self.events_base.clone(),
            workspace: self.w().to_owned(),
            creds: self.creds.clone(),
            rediscover: self.rediscover.clone(),
            keepalive: self.keepalive,
            cursor: self.cursor.clone(),
            permalinks: self.permalinks.clone(),
            keys: self.keys.clone(),
        })
    }

    fn react(
        &self,
        id: &MessageId,
        emoji: &EmojiRef,
        add: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, emoji) = (id.clone(), map::emoji_to_wire(emoji));
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::reaction(self.w(), &id.conversation.0, micros(&id.ts)?, &emoji);
            if add {
                self.api.put_empty(&path).await
            } else {
                self.api.delete(&path).await
            }
        }))
    }

    fn mark_thread_read(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, root, ts) = (c.clone(), root.clone(), ts.clone());
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::thread_read(self.w(), &c.0, micros(&root)?);
            self.api
                .post_empty(&path, &p::MarkRead { ts: micros(&ts)? })
                .await
        }))
    }

    fn custom_emoji(&self) -> BoxFuture<'_, Result<Vec<domain::CustomEmoji>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=200", p::paths::emoji(self.w()));
            let all: Vec<p::Emoji> = self.all(&path).await?;
            Ok(all.into_iter().filter_map(map::custom_emoji).collect())
        }))
    }

    fn fetch(&self, url: &RemoteUrl, max: u64) -> BoxFuture<'_, Result<Vec<u8>, ProviderError>> {
        let url = url.clone();
        Box::pin(crate::send::sendable(async move {
            let resp = self.api.get_own(&url.0, Some(max)).await?;
            read_limited(resp, max).await
        }))
    }

    fn download(
        &self,
        url: &RemoteUrl,
        dest: &std::path::Path,
    ) -> BoxFuture<'_, Result<u64, ProviderError>> {
        let (url, dest) = (url.clone(), dest.to_owned());
        #[cfg(not(feature = "desktop"))]
        {
            let _ = (url, dest);
            // The browser has no file system: the shell saves the bytes itself.
            return Box::pin(crate::send::sendable(async {
                Err(ProviderError::Unsupported)
            }));
        }
        #[cfg(feature = "desktop")]
        Box::pin(crate::send::sendable(async move {
            use tokio::io::AsyncWriteExt;
            let mut resp = self.api.get_own(&url.0, None).await?;
            let io = |e: std::io::Error| ProviderError::Other(e.to_string());
            let mut f = tokio::fs::File::create(&dest).await.map_err(io)?;
            let mut n = 0u64;
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| ProviderError::Network(e.to_string()))?
            {
                f.write_all(&chunk).await.map_err(io)?;
                n += chunk.len() as u64;
            }
            f.flush().await.map_err(io)?;
            Ok(n)
        }))
    }

    fn upload(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: Vec<Upload>,
        text: Option<&str>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let (c, text) = (c.clone(), text.map(str::to_owned));
        Box::pin(crate::send::sendable(async move {
            let root = thread.as_ref().map(micros).transpose()?;
            let mut ids = Vec::new();
            for (i, f) in files.iter().enumerate() {
                let bytes: crate::http::Body = match &f.source {
                    domain::UploadSource::Bytes(b) => b.clone().into(),
                    domain::UploadSource::Path(p) => read_upload_file(p).await?.into(),
                };
                let ticket: p::UploadTicket = self
                    .api
                    .post(
                        &p::paths::files(self.w()),
                        &p::CreateFile {
                            name: f.name.to_string(),
                            mime: f.mime.to_string(),
                            size: bytes.len() as u64,
                            idempotency_key: Some(format!("{}:{i}", id.0)),
                            clip: None,
                        },
                    )
                    .await?;
                self.api.put_target(&ticket.upload, bytes).await?;
                let done: p::File = self
                    .api
                    .post(
                        &p::paths::file_complete(self.w(), &ticket.file.id),
                        &serde_json::json!({}),
                    )
                    .await?;
                ids.push(done.id);
            }
            let (content, text) = match &text {
                Some(t) => split_outgoing(t),
                None => (None, None),
            };
            let body = p::PostMessage {
                content,
                text,
                thread_root: root,
                broadcast: false,
                files: ids,
                client_msg_id: Some(id.0.to_string()),
            };
            let m: p::Message = self
                .api
                .post(&p::paths::messages(self.w(), &c.0), &body)
                .await?;
            Ok(self.msg(m))
        }))
    }

    fn web_origin(&self) -> Option<String> {
        self.web_origin.clone()
    }

    fn web_url(&self, id: &MessageId) -> Option<String> {
        self.permalinks
            .url(&id.conversation.0, micros(&id.ts).ok()?)
    }

    fn search_messages(
        &self,
        q: &domain::SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Page<MessageHit>, ProviderError>> {
        let (q, cursor) = (q.clone(), cursor.map(|c| c.to_string()));
        Box::pin(crate::send::sendable(async move {
            let page: p::Page<p::MessageHit> = self
                .api
                .get(&format!(
                    "{}?{}",
                    p::paths::search_messages(self.w()),
                    search_query(&q, cursor, limit).to_query()
                ))
                .await?;
            Ok(Page {
                items: page
                    .items
                    .into_iter()
                    .map(|h| MessageHit {
                        message: self.msg(h.message),
                        snippet: map::snippet(&h.snippet).into(),
                        source: domain::HitSource::Remote,
                    })
                    .collect(),
                next: page.next_cursor.map(|c| c.as_str().into()),
            })
        }))
    }

    fn search_files(
        &self,
        q: &domain::SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Page<FileHit>, ProviderError>> {
        let (q, cursor) = (q.clone(), cursor.map(|c| c.to_string()));
        Box::pin(crate::send::sendable(async move {
            let page: p::Page<p::FileHit> = self
                .api
                .get(&format!(
                    "{}?{}",
                    p::paths::search_files(self.w()),
                    search_query(&q, cursor, limit).to_query()
                ))
                .await?;
            Ok(Page {
                items: page
                    .items
                    .into_iter()
                    .map(|h| FileHit {
                        file: map::file(h.file),
                        conversation: Some(ConversationId(h.conversation.as_str().into())),
                        author: h.author.as_deref().map(map::uid),
                        ts: Some(map::ts_from_micros(h.ts)),
                        created: None,
                    })
                    .collect(),
                next: page.next_cursor.map(|c| c.as_str().into()),
            })
        }))
    }

    fn search_conversations(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, ProviderError>> {
        let text = text.to_owned();
        Box::pin(crate::send::sendable(async move {
            let path = format!(
                "{}?q={}&limit={limit}",
                p::paths::search_conversations(self.w()),
                p::encode_component(&text)
            );
            let page: p::Page<p::Conversation> = self.api.get(&path).await?;
            Ok(page.items.into_iter().map(map::conversation).collect())
        }))
    }

    fn search_people(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        let text = text.to_owned();
        Box::pin(crate::send::sendable(async move {
            let path = format!(
                "{}?query={}&limit={limit}",
                p::paths::members(self.w()),
                p::encode_component(&text)
            );
            let page: p::Page<p::Member> = self.api.get(&path).await?;
            Ok(page.items.into_iter().map(map::member).collect())
        }))
    }

    fn live_calls(&self) -> BoxFuture<'_, Result<Vec<domain::LiveCall>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=100", p::paths::calls(self.w()));
            // Each call as JSON too: whether it is a webinar is not in the
            // typed call.
            let all: Vec<serde_json::Value> = self.all(&path).await?;
            Ok(all
                .into_iter()
                .filter_map(|v| {
                    let kind: crate::webinar::CallKind =
                        serde_json::from_value(v.clone()).unwrap_or_default();
                    let c: p::Call = serde_json::from_value(v).ok()?;
                    c.ended.is_none().then(|| domain::LiveCall {
                        webinar: crate::webinar::live_call_webinar(&kind),
                        ..map::live_call(&c)
                    })
                })
                .collect())
        }))
    }

    fn decline_live_call(
        &self,
        _c: &ConversationId,
        id: &domain::LiveCallId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.0.to_string();
        Box::pin(crate::send::sendable(async move {
            self.api
                .post_empty(
                    &p::paths::call_decline(self.w(), &id),
                    &serde_json::json!({}),
                )
                .await
        }))
    }

    /// Starts the conversation's call, or joins the one that is running.
    fn call_surface(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<domain::CallSurface, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let r: p::StartCallResponse = self
                .api
                .post(
                    &p::paths::start_call(self.w(), &c.0),
                    &serde_json::json!({}),
                )
                .await?;
            let title = r.call.name.clone().unwrap_or_default();
            map::call_surface(&title, &r.join)
                .ok_or_else(|| ProviderError::Other("the call address is not usable".into()))
        }))
    }

    /// Starts the conversation's call, or joins the one that is running, for
    /// the relay; each answer carries fresh tickets. A running webinar is
    /// joined in the role the server gives.
    fn relay_call_join(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<domain::RelayCallJoin, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            self.relay_join_for(&c, None).await
        }))
    }

    fn start_webinar(
        &self,
        c: &ConversationId,
        w: &domain::WebinarStart,
    ) -> BoxFuture<'_, Result<domain::RelayCallJoin, ProviderError>> {
        let c = c.clone();
        let w = w.clone();
        Box::pin(crate::send::sendable(async move {
            if !self.capabilities().call_webinars {
                return Err(ProviderError::Unsupported);
            }
            self.relay_join_for(&c, Some(w)).await
        }))
    }

    fn set_call_role(
        &self,
        _c: &ConversationId,
        call: &str,
        user: &str,
        role: domain::CallRole,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = crate::webinar::role_path(self.w(), call, user);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let body = crate::webinar::PutRole {
                role: crate::webinar::role_wire(role),
            };
            self.api.put_json(&path, &body).await
        }))
    }

    fn call_attendees(
        &self,
        _c: &ConversationId,
        call: &str,
        cursor: Option<&str>,
    ) -> BoxFuture<'_, Result<domain::CallAttendeePage, ProviderError>> {
        let path = crate::webinar::attendees_path(self.w(), call, cursor, 100);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let page: crate::webinar::Attendees = self.api.get(&path).await?;
            Ok(page.into())
        }))
    }

    /// `PUT /calls/{id}/state` with the hand flag (an attendee may set only
    /// that one).
    fn set_call_hand(
        &self,
        _c: &ConversationId,
        call: &str,
        up: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let call = call.to_owned();
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let body = p::PutCallState {
                hand: Some(up),
                ..Default::default()
            };
            self.put_state(&call, &body).await.map(|_| ())
        }))
    }

    /// `POST /calls/{id}/reactions` (§9.5).
    fn send_call_reaction(
        &self,
        _c: &ConversationId,
        call: &str,
        emoji: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = format!("{}/reactions", p::paths::call(self.w(), call));
        let body = p::PostCallReaction {
            emoji: emoji.to_owned(),
        };
        Box::pin(crate::send::sendable(async move {
            if !self.capabilities().relay_calls {
                return Err(ProviderError::Unsupported);
            }
            self.api.post_empty(&path, &body).await
        }))
    }

    fn post_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        text: &str,
        anonymous: bool,
    ) -> BoxFuture<'_, Result<domain::CallQuestion, ProviderError>> {
        let path = crate::webinar::questions_path(self.w(), call);
        let text = text.to_owned();
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let body = crate::webinar::PostQuestion {
                text: &text,
                anonymous,
            };
            let q: crate::webinar::WireQuestion = self.api.post(&path, &body).await?;
            Ok(q.into())
        }))
    }

    fn call_questions(
        &self,
        _c: &ConversationId,
        call: &str,
    ) -> BoxFuture<'_, Result<Vec<domain::CallQuestion>, ProviderError>> {
        let path = crate::webinar::questions_path(self.w(), call);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let list: crate::webinar::Questions = self.api.get(&path).await?;
            Ok(list.items.into_iter().map(Into::into).collect())
        }))
    }

    fn vote_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
        on: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = crate::webinar::vote_path(self.w(), call, question);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            if on {
                self.api.put_empty(&path).await
            } else {
                self.api.delete(&path).await
            }
        }))
    }

    fn set_call_question_state(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
        state: domain::CallQuestionState,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = crate::webinar::question_path(self.w(), call, question);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            let body = crate::webinar::PatchQuestion {
                state: crate::webinar::state_wire(state),
            };
            self.api
                .send_json(crate::http::Method::PATCH, &path, Some(&body))
                .await
                .map(|_| ())
                .map_err(|(e, _)| e)
        }))
    }

    fn delete_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = crate::webinar::question_path(self.w(), call, question);
        Box::pin(crate::send::sendable(async move {
            self.webinars()?;
            self.api.delete(&path).await
        }))
    }

    fn remove_call_participant(
        &self,
        _c: &ConversationId,
        call: &str,
        user: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let path = crate::webinar::remove_path(self.w(), call, user);
        Box::pin(crate::send::sendable(async move {
            self.api.delete(&path).await
        }))
    }

    /// `POST /calls/{id}/guest-links`: a new link of a webinar, straight
    /// into the audience (no lobby).
    fn call_guest_link(
        &self,
        _c: &ConversationId,
        call: &str,
    ) -> BoxFuture<'_, Result<String, ProviderError>> {
        let path = crate::webinar::guest_links_path(self.w(), call);
        Box::pin(crate::send::sendable(async move {
            let body = crate::webinar::GuestLinkBody { lobby: false };
            let link: p::CreatedCallGuestLink = self.api.post(&path, &body).await?;
            Ok(link.url)
        }))
    }

    /// `PUT /calls/{id}/state` with the camera or screen flag. The server
    /// answers `409` when turning one on would pass the call's cap (P§9.5).
    fn set_call_media(
        &self,
        _c: &ConversationId,
        call: &str,
        media: domain::CallMedia,
        on: bool,
    ) -> BoxFuture<'_, Result<domain::CallMediaAnswer, ProviderError>> {
        let call = call.to_owned();
        Box::pin(crate::send::sendable(async move {
            if !self.capabilities().relay_calls {
                return Err(ProviderError::Unsupported);
            }
            let body = map::call_media_state(media, on);
            let full = self.put_state(&call, &body).await?;
            Ok(if full && on {
                domain::CallMediaAnswer::Full
            } else {
                domain::CallMediaAnswer::Allowed
            })
        }))
    }

    fn leave_live_call(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=100", p::paths::calls(self.w()));
            let all: Vec<p::Call> = self.all(&path).await?;
            for call in all.iter().filter(|k| k.conversation == *c.0) {
                self.api
                    .post_empty(
                        &p::paths::call_leave(self.w(), &call.id),
                        &serde_json::json!({}),
                    )
                    .await?;
            }
            Ok(())
        }))
    }

    fn members(&self, ids: &[UserId]) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        let ids: Vec<String> = ids.iter().map(|u| u.0.to_string()).collect();
        Box::pin(crate::send::sendable(async move {
            let mut out = Vec::new();
            for chunk in ids.chunks(100) {
                let path = format!(
                    "{}?ids={}",
                    p::paths::members(self.w()),
                    p::encode_component(&chunk.join(","))
                );
                let page: p::Page<p::Member> = self.api.get(&path).await?;
                out.extend(page.items.into_iter().map(map::member));
            }
            Ok(out)
        }))
    }

    fn pins(&self, c: &ConversationId) -> BoxFuture<'_, Result<Vec<Pin>, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let page: p::Page<p::Pin> = self.api.get(&p::paths::pins(self.w(), &c.0)).await?;
            Ok(page.items.into_iter().map(map::pin).collect())
        }))
    }

    fn set_pinned(&self, id: &MessageId, pinned: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::pin(self.w(), &id.conversation.0, micros(&id.ts)?);
            if pinned {
                self.api.put_empty(&path).await
            } else {
                self.api.delete(&path).await
            }
        }))
    }

    fn schedule(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        text: &str,
        post_at: i64,
    ) -> BoxFuture<'_, Result<domain::ScheduledMessage, ProviderError>> {
        let (c, text) = (c.clone(), text.to_owned());
        Box::pin(crate::send::sendable(async move {
            let (content, text) = split_outgoing(&text);
            let body = p::CreateScheduled {
                message: p::PostMessage {
                    content,
                    text,
                    thread_root: thread.as_ref().map(micros).transpose()?,
                    broadcast: false,
                    files: Vec::new(),
                    client_msg_id: None,
                },
                conversation: c.0.to_string(),
                post_at: post_at.max(0) as u64 * 1_000_000,
                idempotency_key: None,
            };
            let s: p::Scheduled = self.api.post(&p::paths::scheduled(self.w()), &body).await?;
            Ok(map::scheduled(s))
        }))
    }

    fn scheduled(&self) -> BoxFuture<'_, Result<Vec<domain::ScheduledMessage>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=100", p::paths::scheduled(self.w()));
            let all: Vec<p::Scheduled> = self.all(&path).await?;
            Ok(all.into_iter().map(map::scheduled).collect())
        }))
    }

    fn delete_scheduled(
        &self,
        s: &domain::ScheduledMessage,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = s.id.0.to_string();
        Box::pin(crate::send::sendable(async move {
            self.api
                .delete(&p::paths::scheduled_item(self.w(), &id))
                .await
        }))
    }

    fn reminders(&self) -> BoxFuture<'_, Result<Vec<domain::Reminder>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=200", p::paths::reminders(self.w()));
            let all: Vec<p::Reminder> = self.all(&path).await?;
            Ok(all.into_iter().map(map::reminder).collect())
        }))
    }

    fn add_reminder(
        &self,
        text: &str,
        when: &str,
        _due: Option<&domain::Due>,
        user: Option<&UserId>,
    ) -> BoxFuture<'_, Result<domain::Reminder, ProviderError>> {
        let (text, when, user) = (text.to_owned(), when.to_owned(), user.cloned());
        Box::pin(crate::send::sendable(async move {
            // The server wants a time, so the phrase is read here, in the
            // person's own time zone.
            let now = jiff::Timestamp::now().to_zoned_datetime(self.own_zone().await);
            let due = domain::parse_when(&when, &now).ok_or_else(|| {
                ProviderError::Other(format!("the reminder time `{when}` is not understood"))
            })?;
            let body = p::CreateReminder {
                text,
                at: due.at.max(0) as u64 * 1_000_000,
                recurrence: map::recurrence(due.recurring, due.interval_secs),
                user: user.map(|u| u.0.to_string()),
                message: None,
                conversation: None,
                idempotency_key: None,
            };
            let r: p::Reminder = self.api.post(&p::paths::reminders(self.w()), &body).await?;
            Ok(map::reminder(r))
        }))
    }

    fn complete_reminder(
        &self,
        id: &domain::ReminderId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.0.to_string();
        Box::pin(crate::send::sendable(async move {
            self.api
                .post_empty(
                    &p::paths::reminder_complete(self.w(), &id),
                    &serde_json::json!({}),
                )
                .await
        }))
    }

    fn delete_reminder(&self, id: &domain::ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.0.to_string();
        Box::pin(crate::send::sendable(async move {
            self.api.delete(&p::paths::reminder(self.w(), &id)).await
        }))
    }

    fn profile(&self, u: &UserId) -> BoxFuture<'_, Result<domain::Profile, ProviderError>> {
        let u = u.0.to_string();
        Box::pin(crate::send::sendable(async move {
            let m: p::MemberProfile = self
                .api
                .get(&p::paths::member_profile(self.w(), &u))
                .await?;
            Ok(map::profile(m))
        }))
    }

    fn set_presence(
        &self,
        setting: domain::PresenceSetting,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let setting = match setting {
                domain::PresenceSetting::Auto => p::PresenceSetting::Auto,
                domain::PresenceSetting::Away => p::PresenceSetting::Away,
            };
            self.api
                .put_json(p::paths::me_presence(), &p::Presence { setting })
                .await
        }))
    }

    fn dnd(&self) -> BoxFuture<'_, Result<domain::DndStatus, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let d: p::Dnd = self.api.get(p::paths::me_dnd()).await?;
            Ok(map::dnd(&d))
        }))
    }

    fn dnd_users(
        &self,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<std::collections::HashMap<UserId, domain::DndStatus>, ProviderError>>
    {
        let ids: Vec<String> = users.iter().map(|u| u.0.to_string()).collect();
        Box::pin(crate::send::sendable(async move {
            let mut out = std::collections::HashMap::new();
            for chunk in ids.chunks(100) {
                let path = format!(
                    "{}?users={}",
                    p::paths::dnd(self.w()),
                    p::encode_component(&chunk.join(","))
                );
                let map: p::DndMap = self.api.get(&path).await?;
                out.extend(map.into_iter().map(|(u, d)| (map::uid(&u), map::dnd(&d))));
            }
            Ok(out)
        }))
    }

    fn snooze(&self, minutes: u32) -> BoxFuture<'_, Result<domain::DndStatus, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let now = jiff::Timestamp::now().as_microsecond().max(0) as u64;
            let until = now + u64::from(minutes) * 60 * 1_000_000;
            let d: p::Dnd = self
                .api
                .put(
                    p::paths::me_dnd(),
                    &p::PutDnd {
                        snooze_until: Some(Some(until)),
                        schedule: None,
                        ..p::PutDnd::default()
                    },
                )
                .await?;
            Ok(map::dnd(&d))
        }))
    }

    fn end_snooze(&self) -> BoxFuture<'_, Result<domain::DndStatus, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let d: p::Dnd = self
                .api
                .put(
                    p::paths::me_dnd(),
                    &p::PutDnd {
                        snooze_until: Some(None),
                        schedule: None,
                        ..p::PutDnd::default()
                    },
                )
                .await?;
            Ok(map::dnd(&d))
        }))
    }

    fn notify_prefs(
        &self,
    ) -> BoxFuture<
        '_,
        Result<std::collections::HashMap<ConversationId, domain::ConversationPrefs>, ProviderError>,
    > {
        Box::pin(crate::send::sendable(async move {
            // The levels and mute flags travel on the conversations of the
            // bootstrap; this reads them without touching the event cursor.
            let b: p::Bootstrap = self.api.get(&p::paths::bootstrap(self.w())).await?;
            Ok(b.conversations
                .iter()
                .filter(|c| c.is_member)
                .map(|c| {
                    (
                        ConversationId(c.id.as_str().into()),
                        domain::ConversationPrefs {
                            level: map::notify_level(&c.notify_level),
                            muted: c.is_muted,
                        },
                    )
                })
                .collect())
        }))
    }

    fn set_notify_prefs(
        &self,
        c: &ConversationId,
        prefs: domain::ConversationPrefs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            self.api
                .put_json(
                    &p::paths::conversation_prefs(self.w(), &c.0),
                    &map::prefs_body(prefs),
                )
                .await
        }))
    }

    fn bookmarks(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<domain::Bookmark>, ProviderError>> {
        let c = c.clone();
        Box::pin(crate::send::sendable(async move {
            let path = format!("{}?limit=100", p::paths::bookmarks(self.w(), &c.0));
            let all: Vec<p::Bookmark> = self.all(&path).await?;
            Ok(all.into_iter().map(|b| map::bookmark(&c.0, b)).collect())
        }))
    }

    fn add_bookmark(
        &self,
        c: &ConversationId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<domain::Bookmark, ProviderError>> {
        let (c, title, link) = (c.clone(), title.to_owned(), link.to_owned());
        Box::pin(crate::send::sendable(async move {
            let body = p::CreateBookmark {
                title,
                url: link,
                emoji: None,
                position: None,
                idempotency_key: None,
            };
            let b: p::Bookmark = self
                .api
                .post(&p::paths::bookmarks(self.w(), &c.0), &body)
                .await?;
            Ok(map::bookmark(&c.0, b))
        }))
    }

    fn edit_bookmark(
        &self,
        c: &ConversationId,
        id: &domain::BookmarkId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<domain::Bookmark, ProviderError>> {
        let (c, id, title, link) = (
            c.clone(),
            id.0.to_string(),
            title.to_owned(),
            link.to_owned(),
        );
        Box::pin(crate::send::sendable(async move {
            let body = p::PatchBookmark {
                title: Some(title),
                url: Some(link),
                ..Default::default()
            };
            let b: p::Bookmark = self
                .api
                .patch(&p::paths::bookmark(self.w(), &c.0, &id), &body)
                .await?;
            Ok(map::bookmark(&c.0, b))
        }))
    }

    fn remove_bookmark(
        &self,
        c: &ConversationId,
        id: &domain::BookmarkId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, id) = (c.clone(), id.0.to_string());
        Box::pin(crate::send::sendable(async move {
            self.api
                .delete(&p::paths::bookmark(self.w(), &c.0, &id))
                .await
        }))
    }

    fn saved(
        &self,
        filter: domain::SavedFilter,
        cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<domain::SavedItem>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let mut path = format!("{}?limit=50", p::paths::saved(self.w()));
            if let Some(state) = map::saved_state(filter) {
                path.push_str(&format!("&state={}", state.as_str()));
            }
            if let Some(c) = &cursor {
                path.push_str(&format!("&cursor={}", p::encode_component(c)));
            }
            let page: p::Page<p::SavedItem> = self.api.get(&path).await?;
            Ok(Page {
                // Without a `state` query the server lists every state.
                items: page
                    .items
                    .into_iter()
                    .map(map::saved)
                    .filter(|i| filter.admits(i))
                    .collect(),
                next: page.next_cursor.map(|c| c.as_str().into()),
            })
        }))
    }

    fn set_saved(&self, id: &MessageId, saved: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::saved_item(self.w(), &id.conversation.0, micros(&id.ts)?);
            if saved {
                self.api.put_json(&path, &p::PutSaved::default()).await
            } else {
                self.api.delete(&path).await
            }
        }))
    }

    fn update_saved(
        &self,
        id: &MessageId,
        change: domain::SavedChange,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(crate::send::sendable(async move {
            let path = p::paths::saved_item(self.w(), &id.conversation.0, micros(&id.ts)?);
            self.api.put_json(&path, &map::put_saved(&change)).await
        }))
    }

    fn thread_inbox(
        &self,
        cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<domain::InboxThread>, ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let mut path = format!("{}?limit=50", p::paths::threads_inbox(self.w()));
            if let Some(c) = &cursor {
                path.push_str(&format!("&cursor={}", p::encode_component(c)));
            }
            let page: p::Page<p::ThreadInboxItem> = self.api.get(&path).await?;
            Ok(Page {
                items: page.items.into_iter().map(map::inbox_thread).collect(),
                next: page.next_cursor.map(|c| c.as_str().into()),
            })
        }))
    }

    fn user_active(&self) {
        self.activity.touch();
    }

    fn watch_presence(&self, users: &[UserId]) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.watch
            .set(users.iter().map(|u| u.0.to_string()).collect());
        Box::pin(std::future::ready(Ok(())))
    }

    fn set_status(&self, s: Option<domain::Status>) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(crate::send::sendable(async move {
            let body = match s {
                Some(s) => p::Status {
                    emoji: s.emoji.as_ref().map(map::emoji_to_wire).unwrap_or_default(),
                    text: s.text.to_string(),
                    expires: s.expires.map(|secs| secs.max(0) as u64 * 1_000_000),
                },
                None => p::Status {
                    emoji: String::new(),
                    text: String::new(),
                    expires: None,
                },
            };
            self.api.put_json(p::paths::me_status(), &body).await
        }))
    }
}

/// The wire query of a domain search.
fn search_query(q: &domain::SearchQuery, cursor: Option<String>, limit: u32) -> p::SearchQuery {
    p::SearchQuery {
        q: (!q.text.is_empty()).then(|| q.text.to_string()),
        in_: q.conversations.iter().map(|c| c.0.to_string()).collect(),
        from: q.authors.iter().map(|u| u.0.to_string()).collect(),
        with: q.with.iter().map(|u| u.0.to_string()).collect(),
        to: q.to.iter().map(|u| u.0.to_string()).collect(),
        is: if q.is_thread {
            vec!["thread".to_owned()]
        } else {
            Vec::new()
        },
        before: q
            .before
            .map(|d| map::day_micros(d.year().into(), d.month().into(), d.day().into())),
        after: q
            .after
            .map(|d| map::day_micros(d.year().into(), d.month().into(), d.day().into())),
        has: q
            .has
            .iter()
            .map(|h| {
                match h {
                    domain::Has::File => "file",
                    domain::Has::Link => "link",
                    domain::Has::Reaction => "reaction",
                    domain::Has::Pin => "pin",
                }
                .to_owned()
            })
            .collect(),
        limit: Some(limit),
        cursor,
        ..Default::default()
    }
}

/// The content of an upload that is a file on disk.
#[cfg(feature = "desktop")]
async fn read_upload_file(path: &std::path::Path) -> Result<Vec<u8>, ProviderError> {
    tokio::fs::read(path)
        .await
        .map_err(|e| ProviderError::Other(e.to_string()))
}

/// The browser has no file system: it uploads bytes from its own file input.
#[cfg(not(feature = "desktop"))]
async fn read_upload_file(_path: &std::path::Path) -> Result<Vec<u8>, ProviderError> {
    Err(ProviderError::Unsupported)
}

/// The body of `resp`, refused as soon as it is over `max` bytes: by its
/// length header, else piece by piece as it arrives. One loop for every
/// target; the browser transport hands the body over whole as one piece, so
/// there the check follows the transport's own read.
async fn read_limited(mut resp: crate::http::Response, max: u64) -> Result<Vec<u8>, ProviderError> {
    if resp.content_length().is_some_and(|n| n > max) {
        return Err(ProviderError::TooLarge);
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?
    {
        if out.len() as u64 + chunk.len() as u64 > max {
            return Err(ProviderError::TooLarge);
        }
        if out.is_empty() {
            // The first piece (the whole body, for a buffered answer) is
            // taken as it is, not copied.
            out = chunk;
        } else {
            out.extend_from_slice(&chunk);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod search_query_tests {
    use super::search_query;

    #[test]
    fn maps_with_to_and_thread() {
        let u = |s: &str| domain::UserId(std::sync::Arc::from(s));
        let q = domain::SearchQuery {
            with: vec![u("U1")],
            to: vec![u("U2")],
            is_thread: true,
            exclude_authors: vec![u("U3")],
            ..Default::default()
        };
        let w = search_query(&q, None, 20);
        assert_eq!(w.with, ["U1"]);
        assert_eq!(w.to, ["U2"]);
        assert_eq!(w.is, ["thread"]);
        let w = search_query(&domain::SearchQuery::default(), None, 20);
        assert!(w.with.is_empty() && w.to.is_empty() && w.is.is_empty());
    }
}
