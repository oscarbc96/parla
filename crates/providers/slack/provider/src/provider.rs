use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Most `saved.list` requests one `saved()` call makes while the tab's filter
/// leaves nothing.
const SAVED_READS: usize = 5;

use domain::{
    ActivityItem, Bookmark, BookmarkId, InboxThread, Pin, SavedChange, SavedFilter, SavedItem,
};
use domain::{
    Bootstrap, CallSurface, Capabilities, ChatProvider, ClientMsgId, ContentParser,
    ConversationCounts, ConversationId, ConversationKind, CustomEmoji, EmojiRef, ExtCodec, FileId,
    HistoryPage, LiveCall, LiveCallId, MediaCapability, Message, MessageId, MessageTs,
    NativeCallJoin, Page, ProviderError, ProviderEvent, Reminder, ReminderId, RemoteUrl,
    ScheduleId, ScheduledMessage, SecretText, SurfaceCookie, Upload, UserId,
};
use domain::{
    ConversationPrefs, DndStatus, ListDoc, MAX_LIST_ROWS, PresenceSetting, Profile, Status,
};
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use settings::WorkspaceKey;
use slack_api::{
    ApiError, ClientConfig, LaterTarget, PresenceMode, Priority, SessionCookie, WebClient,
    XoxcToken,
};
use slack_auth::WorkspaceCredentials;
use slack_realtime::conn::{ConnConfig, ConnEvent, RealtimeHandle, spawn};
use slack_realtime::event::{NOTIFY_PREF_NAMES, Outgoing, SlackEvent};
use slack_realtime::url::ClientBuilt;
use tokio::sync::{broadcast, mpsc};
use url::Url;

use crate::channel_admin::AdminOp;
use crate::ext;
use crate::files::map_file;
use crate::huddles::map_room;
use crate::map::{
    group_dm_fallback_open, level_value, map_activity, map_bookmark, map_conversation, map_counts,
    map_dnd, map_error, map_events_as, map_inbox, map_keywords, map_message_as, map_notify_prefs,
    map_pin, map_profile, map_saved, thread_mentions_of, ts_opt, user_id,
};
use crate::reminders;

/// Upper bound on `chat.scheduledMessages.list` pages fetched in all.
const MAX_SCHEDULED_PAGES: usize = 20;

/// Most users one `dnd_users` call answers for; more is refused, not silently cut.
const DND_USERS_MAX: usize = 500;

/// Used when `client.shouldReload` gives no build version.
const FALLBACK_AGENT_VERSION: &str = "0";
/// Upper bound on `users.list` pages fetched in all.
const USERS_MAX_PAGES: usize = 50;
/// Pages bootstrap waits for; within the background burst, so no pacing delay.
const USERS_BOOT_PAGES: usize = 8;
const EVENT_BUFFER: usize = 4096;
/// Ids remembered to drop a message the live socket delivers twice (catch-up does not use it).
const EMITTED_CAP: usize = 8192;
/// Messages with files remembered for refresh.
const FILE_MSGS_CAP: usize = 256;
/// Bot ids whose message-carried name was already announced.
const BOTS_SEEN_CAP: usize = 2048;
/// `users.info` and `bots.info` calls in flight per lookup batch.
const MEMBER_LOOKUP_CONCURRENCY: usize = 4;
const UPLOAD_SHARE_TRIES: usize = 5;
const UPLOAD_SHARE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// Adjusts the websocket connection config.
pub type ConnTune = Arc<dyn Fn(&mut ConnConfig) + Send + Sync>;

/// Websocket settings; the default is the production host and timings.
#[derive(Clone, Default)]
pub struct WsOptions {
    /// Connect base URL; `None` is the production host.
    pub base: Option<Url>,
    /// Adjusts the connection config (timings, headers).
    pub conn: Option<ConnTune>,
}

#[derive(Default)]
pub(crate) struct Seen {
    emitted: HashSet<(String, String)>,
    order: VecDeque<(String, String)>,
}

/// Cached conversation facts needed to name a huddle without a network call.
#[derive(Clone)]
pub(crate) struct CachedConversation {
    pub kind: domain::ConversationKind,
    pub name: Arc<str>,
    pub peer: Option<String>,
    pub member_ids: Vec<String>,
    pub participants: Vec<String>,
}

pub(crate) struct Shared {
    pub client: WebClient,
    pub(crate) self_user: String,
    origin: String,
    tx: broadcast::Sender<ProviderEvent>,
    first_rx: Mutex<Option<broadcast::Receiver<ProviderEvent>>>,
    realtime: Mutex<Option<RealtimeHandle>>,
    expired: AtomicBool,
    pub seen: Mutex<Seen>,
    presence_ids: Mutex<Vec<String>>,
    presence: bool,
    /// Recently emitted messages that carry files, to rebuild them on file events.
    file_msgs: Mutex<VecDeque<Message>>,
    /// A notification-prefs refetch is queued; a burst of `pref_change` frames shares one.
    prefs_pending: AtomicBool,
    /// File ids with a refresh queued; a burst of frames for one file shares one.
    files_pending: Mutex<HashSet<String>>,
    /// One file refresh at a time, so an older `files.info` never lands after a newer one.
    files_read: tokio::sync::Mutex<()>,
    /// One notification-prefs write at a time, so writes reach the workspace in order.
    prefs_write: tokio::sync::Mutex<()>,
    /// One notification-prefs refetch at a time.
    prefs_read: tokio::sync::Mutex<()>,
    /// Bot ids already announced as members from a message's own name.
    bots_seen: Mutex<HashMap<String, bool>>,
    /// Conversation facts cached at bootstrap (and on open) so call titles need
    /// no network call.
    pub(crate) conversations: Mutex<HashMap<String, CachedConversation>>,
    /// Display name by user id or group handle, cached at bootstrap.
    pub(crate) member_names: Mutex<HashMap<String, Arc<str>>>,
    /// The whole section list in order, from the last read of it; live section
    /// frames are read against it. One entry per section, replaced on each read.
    pub(crate) section_order: Mutex<Option<crate::sections::Order>>,
    /// Slack's draft ids by key (bounded, see `drafts`).
    pub(crate) drafts: Mutex<crate::drafts::DraftMap>,
    /// The signed-in workspace's team and organisation, to tell people from
    /// another organisation from the own ones. The organisation is read from
    /// the boot payload.
    home: Mutex<crate::map::Home>,
    /// Names of the organisations of external people (bounded, see `orgs`).
    orgs: Mutex<crate::orgs::Orgs>,
    /// Tokens and views of Parla's own app interactions (bounded).
    pub(crate) interactions: crate::interact::SentTokens,
}

impl Shared {
    /// A fresh `client_token` for a request that may open a dialog, remembered
    /// so the dialog's `view_opened` is recognised as ours.
    fn sent_token(&self) -> String {
        let t = client_token();
        self.interactions.note(&t);
        t
    }

    /// Maps a directory user against the signed-in workspace. An external
    /// person gets the organisation's name when it is known; otherwise the
    /// team is asked once in the background (`team.info` with `team=<id>`, no
    /// retry this session) and the member is re-emitted with the name.
    pub(crate) fn map_member(self: &Arc<Self>, u: slack_api::User) -> domain::Member {
        let home = self.home.lock().unwrap().clone();
        let team = u.team_id.clone();
        let mut m = crate::map::map_user_in(u, &home);
        if m.external && self.orgs.lock().unwrap().note(&team, &mut m) {
            let sh = self.clone();
            tokio::spawn(async move { sh.ask_org(team).await });
        }
        m
    }

    /// A person from a people search. The answer is partial, so they do not wait
    /// for the name of their organisation: that would send them on as an update
    /// and overwrite what is known of them.
    pub(crate) fn map_found_person(&self, u: slack_api::User) -> domain::Member {
        let home = self.home.lock().unwrap().clone();
        let team = u.team_id.clone();
        let mut m = crate::map::map_user_in(u, &home);
        if m.external {
            m.org = self.orgs.lock().unwrap().name_of(&team);
        }
        m
    }

    async fn ask_org(self: Arc<Self>, team: String) {
        match self.client.team_info_of(&team).await {
            Ok(t) if !t.name.is_empty() => {
                let members = self.orgs.lock().unwrap().named(&team, &t.name);
                for m in members {
                    self.emit(ProviderEvent::MemberUpdated(m));
                }
            }
            _ => self.orgs.lock().unwrap().failed(&team),
        }
    }

    /// Remembers the facts a call title needs, so a conversation opened after
    /// bootstrap is named too.
    pub(crate) fn cache_conversation(&self, conv: &domain::Conversation) {
        self.conversations.lock().unwrap().insert(
            conv.id.0.to_string(),
            CachedConversation {
                kind: conv.kind,
                name: conv.name.clone(),
                peer: conv.peer.as_ref().map(|u| u.0.to_string()),
                member_ids: conv.member_ids.iter().map(|u| u.0.to_string()).collect(),
                participants: conv.participants.iter().map(|h| h.to_string()).collect(),
            },
        );
    }

    /// Remembers a message with files (newest wins) for later refreshes.
    pub fn index_files(&self, m: &Message) {
        if m.files.is_empty() {
            return;
        }
        let mut q = self.file_msgs.lock().unwrap();
        q.retain(|o| o.id != m.id);
        q.push_back(m.clone());
        while q.len() > FILE_MSGS_CAP {
            q.pop_front();
        }
    }

    /// A bot message names its author itself (`bot_profile.name`, `username`):
    /// announce that once per bot as a member, so no lookup is needed. A bot
    /// whose message carries no icon gets one `bots.info` read for it.
    pub fn note_bot(self: &Arc<Self>, m: &slack_api::Message) {
        let Some((id, name)) = m.bot_identity() else {
            return;
        };
        let icon = m
            .bot_profile
            .as_ref()
            .and_then(|b| bot_icon(&b.icons))
            .or_else(|| bot_icon(&m.icons));
        {
            let mut seen = self.bots_seen.lock().unwrap();
            if seen.len() >= BOTS_SEEN_CAP {
                seen.clear();
            }
            // Announced again only when an icon turns up after none.
            match seen.get(id) {
                Some(&had_icon) if had_icon || icon.is_none() => return,
                _ => seen.insert(id.to_string(), icon.is_some()),
            };
        }
        let lookup = icon.is_none();
        self.emit(ProviderEvent::MemberUpdated(bot_member(id, name, icon)));
        if lookup {
            let (sh, id, name) = (self.clone(), id.to_string(), name.to_string());
            tokio::spawn(async move { sh.ask_bot_icon(id, name).await });
        }
    }

    /// Best effort: a failure leaves the placeholder.
    async fn ask_bot_icon(self: Arc<Self>, id: String, name: String) {
        let Ok(b) = self.client.bots_info(&id).await else {
            return;
        };
        if let Some(icon) = bot_icon(&b.icons) {
            self.bots_seen.lock().unwrap().insert(id.clone(), true);
            self.emit(ProviderEvent::MemberUpdated(bot_member(
                &id,
                &name,
                Some(icon),
            )));
        }
    }

    fn messages_with_file(&self, id: &str) -> Vec<Message> {
        let q = self.file_msgs.lock().unwrap();
        q.iter()
            .filter(|m| m.files.iter().any(|f| &*f.id.0 == id))
            .cloned()
            .collect()
    }

    /// `files.info` for a changed file, then one `FileChanged` event.
    async fn refresh_file(&self, file_id: &str) {
        let _one_at_a_time = self.files_read.lock().await;
        // Cleared before the read so a change that lands during it queues another.
        self.files_pending.lock().unwrap().remove(file_id);
        if self.messages_with_file(file_id).is_empty() {
            return;
        }
        let info = match self.client.files_info(file_id).await {
            Ok(f) => f,
            Err(e) => {
                if e.is_auth() {
                    self.expire();
                }
                return;
            }
        };
        let fresh = map_file(&info);
        // Only the file travels: the remembered messages go stale (reactions,
        // replies), so the domain patches its own held copies.
        {
            let mut q = self.file_msgs.lock().unwrap();
            for m in q
                .iter_mut()
                .filter(|m| m.files.iter().any(|f| f.id == fresh.id))
            {
                m.files = m
                    .files
                    .iter()
                    .map(|f| {
                        if f.id == fresh.id {
                            fresh.clone()
                        } else {
                            f.clone()
                        }
                    })
                    .collect();
            }
        }
        self.emit(ProviderEvent::FileChanged(fresh));
    }

    /// Forgets a deleted message so a later file change cannot revive it.
    fn forget_message(&self, id: &domain::MessageId) {
        self.file_msgs.lock().unwrap().retain(|m| m.id != *id);
    }

    /// Pages `users.list`: the first [`USERS_BOOT_PAGES`] go to `head`, later
    /// pages are emitted as member updates.
    async fn load_users(
        self: Arc<Self>,
        head: futures::channel::oneshot::Sender<Result<Vec<slack_api::User>, ApiError>>,
    ) {
        let mut head = Some(head);
        let mut first = Vec::new();
        let mut n = 0;
        let mut pages = std::pin::pin!(
            self.client
                .users_list(Priority::Background)
                .take(USERS_MAX_PAGES)
        );
        while let Some(p) = pages.next().await {
            n += 1;
            match (p, head.is_some()) {
                (Ok(v), true) => first.extend(v),
                (Ok(v), false) => {
                    for u in v {
                        let m = self.map_member(u);
                        index_member_names(&mut self.member_names.lock().unwrap(), &m);
                        self.emit(ProviderEvent::MemberUpdated(m));
                    }
                }
                (Err(e), true) => {
                    if let Some(h) = head.take() {
                        let _ = h.send(Err(e));
                    }
                    return;
                }
                (Err(_), false) => return,
            }
            if n == USERS_BOOT_PAGES
                && let Some(h) = head.take()
            {
                let _ = h.send(Ok(std::mem::take(&mut first)));
            }
        }
        if let Some(h) = head.take() {
            let _ = h.send(Ok(first));
        }
    }

    /// Emits the conversations' levels and mutes and the highlight keywords of a read.
    fn emit_notify_prefs(&self, raw: &slack_api::NotifyPrefsRaw) {
        self.emit(ProviderEvent::NotifyPrefsChanged(map_notify_prefs(raw)));
        self.emit(ProviderEvent::NotifyKeywordsChanged(map_keywords(raw)));
    }

    /// Re-reads the notification prefs after a `pref_change` frame and emits them. Best effort:
    /// one attempt at background priority per read, one read at a time. A frame that lands
    /// during a read queues one more refresh (the pending flag is re-checked after it).
    async fn refresh_notify_prefs(&self) {
        let _one_at_a_time = self.prefs_read.lock().await;
        if !self.prefs_pending.load(Ordering::SeqCst) {
            // The read that held the lock already covered this change.
            return;
        }
        loop {
            // Cleared before the read so a change that lands during it queues another.
            self.prefs_pending.store(false, Ordering::SeqCst);
            match self.client.prefs_get_once().await {
                Ok(raw) => self.emit_notify_prefs(&raw),
                Err(e) => {
                    let _ = self.fail(&e);
                }
            }
            if !self.prefs_pending.load(Ordering::SeqCst) {
                break;
            }
        }
    }

    /// Reads the server's "session ends soon" notice and tells the app when the
    /// session ends. Best effort: only an auth failure ends the session; any
    /// other failure leaves the last answer as it was.
    async fn refresh_session_expiry(&self) {
        match self.client.session_warning().await {
            Ok(w) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                self.emit(ProviderEvent::SessionExpiresAt(expires_at(w, now)));
            }
            Err(e) => {
                let _ = self.fail(&e);
            }
        }
    }

    fn emit(&self, e: ProviderEvent) {
        let _ = self.tx.send(e);
    }

    /// Emits a message once; false when it was already emitted.
    pub fn emit_posted(&self, m: Message) -> bool {
        let key = (m.id.conversation.0.to_string(), m.id.ts.0.to_string());
        {
            let mut s = self.seen.lock().unwrap();
            if !s.emitted.insert(key.clone()) {
                return false;
            }
            s.order.push_back(key.clone());
            if s.order.len() > EMITTED_CAP
                && let Some(old) = s.order.pop_front()
            {
                s.emitted.remove(&old);
            }
        }
        self.index_files(&m);
        self.emit(ProviderEvent::MessagePosted(m));
        true
    }

    /// The session is gone: tell the app once and stop the socket for good.
    pub fn expire(&self) {
        if self.expired.swap(true, Ordering::SeqCst) {
            return;
        }
        self.emit(ProviderEvent::SessionExpired);
        self.stop_realtime();
    }

    /// Ends the realtime backoff wait so the next attempt starts now.
    fn retry_realtime(&self) {
        if let Some(h) = self.realtime.lock().unwrap().as_ref() {
            h.retry_now();
        }
    }

    fn stop_realtime(&self) {
        if let Some(h) = self.realtime.lock().unwrap().take() {
            h.shutdown();
        }
    }

    /// Keeps the socket handle unless the session already ended (or the provider was
    /// dropped), checked under the same lock `stop_realtime` takes so a handle stored
    /// just as `expire` runs is still shut down.
    fn store_realtime(&self, handle: RealtimeHandle) {
        let mut slot = self.realtime.lock().unwrap();
        if self.expired.load(Ordering::SeqCst) {
            drop(slot);
            handle.shutdown();
            return;
        }
        *slot = Some(handle);
    }

    pub(crate) fn fail(&self, e: &ApiError) -> ProviderError {
        if e.is_auth() {
            self.expire();
        }
        map_error(e)
    }

    fn send_presence(&self) {
        if !self.presence {
            return;
        }
        let ids = self.presence_ids.lock().unwrap().clone();
        if ids.is_empty() {
            return;
        }
        if let Some(h) = self.realtime.lock().unwrap().as_ref() {
            h.send(Outgoing::PresenceSub {
                id: h.next_id(),
                ids: ids.clone(),
            });
            h.send(Outgoing::PresenceQuery {
                id: h.next_id(),
                ids,
            });
        }
    }
}

/// Maps an API error to this provider's error, expiring the session on an auth failure.
/// Every `ChatProvider` method ends in `.or_fail(&self.sh)?`.
pub(crate) trait OrFail<T> {
    fn or_fail(self, sh: &Shared) -> Result<T, ProviderError>;
}

impl<T> OrFail<T> for Result<T, ApiError> {
    fn or_fail(self, sh: &Shared) -> Result<T, ProviderError> {
        self.map_err(|e| sh.fail(&e))
    }
}

/// A unique id for one `chat.command` call (the web client's `client_token`):
/// the clock and a process counter, never reused.
fn client_token() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

pub struct SlackProvider {
    ws: WorkspaceKey,
    caps: Capabilities,
    pub(crate) sh: Arc<Shared>,
}

impl Drop for SlackProvider {
    /// Sign-out or workspace removal drops the provider: stop the socket, its pings and
    /// reconnects, which would otherwise run (through the pump's `Arc<Shared>`) until exit.
    fn drop(&mut self) {
        self.sh.expired.store(true, Ordering::SeqCst);
        self.sh.stop_realtime();
    }
}

fn dup_secrets(c: &WorkspaceCredentials) -> (XoxcToken, SessionCookie) {
    (c.token.duplicate(), c.cookie.duplicate())
}

impl SlackProvider {
    /// Starts the session socket in the background; production websocket settings.
    pub fn start(
        creds: WorkspaceCredentials,
        cfg: ClientConfig,
        rt: &tokio::runtime::Handle,
    ) -> SlackProvider {
        Self::start_with(creds, cfg, WsOptions::default(), rt)
    }

    pub fn start_with(
        creds: WorkspaceCredentials,
        cfg: ClientConfig,
        ws: WsOptions,
        rt: &tokio::runtime::Handle,
    ) -> SlackProvider {
        Self::start_with_home(creds, cfg, ws, None, rt)
    }

    /// Like `start_with`, with the signed-in organisation known up front:
    /// `enterprise` is the stored account's enterprise id (`Some(None)` for a
    /// stored account without one, a known non-Grid workspace; `None` when
    /// there is no stored account, the organisation is then read from the boot
    /// payload). Seeding it means directory pages mapped before the boot
    /// payload arrives already tell sibling workspaces from other
    /// organisations. The boot payload still overrides it.
    pub fn start_with_home(
        creds: WorkspaceCredentials,
        cfg: ClientConfig,
        ws: WsOptions,
        enterprise: Option<Option<String>>,
        rt: &tokio::runtime::Handle,
    ) -> SlackProvider {
        let (tx, first_rx) = broadcast::channel(EVENT_BUFFER);
        let caps = Capabilities {
            threads: true,
            edit: true,
            delete: true,
            typing: true,
            presence: true,
            presence_watch: true,
            open_direct: true,
            group_direct: true,
            close_direct: true,
            // `users.list` stops at USERS_MAX_PAGES and streams after boot.
            members_partial: true,
            scheduled_send: true,
            // Confirmed by the huddle captures (docs/providers/slack/web-client/huddles.md).
            live_calls: true,
            // `rooms.notifyMember`, observed live in the web client 2026-12-15 (no fixture).
            live_call_invite: true,
            call_surface: true,
            native_calls: true,
            custom_emoji: true,
            canvases: true,
            lists: true,
            workflows: true,
            user_groups: true,
            search: true,
            dnd: true,
            status: true,
            // `users.profile.set`, `team.profile.get` and the photo calls were captured on
            // 2026-12-14 (people.md, "Edit own profile and photo").
            profile_edit: true,
            profile_photo: true,
            notify_prefs: true,
            notify_keywords: true,
            // Reminders are Later items with a due date, recorded in the web client
            // (docs/providers/slack/web-client/saved.md); snooze and a message reminder use the
            // same `saved.update` and `saved.add`.
            reminders: true,
            reminder_snooze: true,
            message_reminders: true,
            // `saved.list`, `saved.add` and `saved.update` were captured on 2026-12-13
            // (saved.md); archiving is not, so the Later view cannot archive yet.
            saved: true,
            saved_manage: true,
            // The archive call is not captured yet (PAR-076, saved.md).
            saved_archive: false,
            // `activity.feed` and `activity.markRead` were captured on 2026-12-15
            // (docs/providers/slack/web-client/activity.md).
            activity: true,
            // Recorded live on 2026-12-13 (threads.md).
            thread_inbox: true,
            // Recorded live on 2026-12-13 (pins.md).
            pins: true,
            // Channel bookmarks: recorded live on 2026-12-13 (bookmarks.md).
            bookmarks: true,
            member_lookup: true,
            // Seen in the 2026-11-24 web-client capture (conversations.md "Channel admin").
            channel_admin: true,
            // `conversations.kick`, captured 2026-12-13 (conversations.md "Removing a member").
            remove_member: true,
            // `chat.command` with `/yo`, captured 2026-12-13 (messages.md "/me").
            me_messages: true,
            // Captured 2026-12-15 (interactivity.md): `blocks.actions`, `views.submit`,
            // `client.appCommands`, `apps.actions.v2.execute`.
            interactive_controls: true,
            app_shortcuts: true,
            delete_files: true,
            // `chat.shareMessage`, captured 2026-12-15 (messages.md "Forward").
            forward: true,
            // `commands.list` and `chat.command` with an `app_id`, captured 2026-12-15
            // (messages.md "App commands").
            app_commands: true,
            // `conversations.info`, for a live change to a channel not held yet.
            conversation_lookup: true,
            conversation_stars: true,
            // Recorded live on 2026-12-11 (sections.md); the list read is hand-built.
            sidebar_sections: true,
            // Recorded live on 2026-12-15 (drafts.md).
            drafts_sync: true,
            // Recorded live on 2026-11-24 (messages.md "Thread follow").
            thread_follow: true,
            files: true,
            read_state: true,
            search_messages: true,
            search_files: true,
            // Recorded live on 2026-12-15 (search.md "Files page").
            list_files: true,
            // Message search always sends `sort=timestamp`, `sort_dir=desc`
            // (search.md); no other order is documented.
            search_sorts: &[domain::SearchSort::Newest],
            ..Capabilities::default()
        };
        let recorder = slack_api::recorder_from_env();
        let (token, cookie) = dup_secrets(&creds);
        let cfg_retry = cfg.clone();
        let client = WebClient::new(cfg, token, cookie);
        let sh = Arc::new(Shared {
            client: match (client, &recorder) {
                (Ok(c), Some(r)) => c.with_recorder(r.clone()),
                (Ok(c), None) => c,
                // Cannot happen with a validated token and cookie; retry the
                // build once more, which panics if the HTTP stack is unusable.
                (Err(_), _) => unreachable_client(&creds, cfg_retry, &recorder),
            },
            self_user: creds.user_id.clone(),
            origin: creds.url.as_str().trim_end_matches('/').to_string(),
            tx,
            first_rx: Mutex::new(Some(first_rx)),
            realtime: Mutex::new(None),
            expired: AtomicBool::new(false),
            seen: Mutex::new(Seen::default()),
            presence_ids: Mutex::new(Vec::new()),
            presence: caps.presence,
            file_msgs: Mutex::new(VecDeque::new()),
            files_pending: Mutex::new(HashSet::new()),
            files_read: tokio::sync::Mutex::new(()),
            prefs_pending: AtomicBool::new(false),
            prefs_write: tokio::sync::Mutex::new(()),
            prefs_read: tokio::sync::Mutex::new(()),
            bots_seen: Mutex::new(HashMap::new()),
            conversations: Mutex::new(HashMap::new()),
            member_names: Mutex::new(HashMap::new()),
            section_order: Mutex::new(None),
            drafts: Mutex::new(crate::drafts::DraftMap::default()),
            home: Mutex::new(match enterprise {
                Some(e) => crate::map::Home::new(creds.workspace.id.0.to_string(), e),
                None => crate::map::Home::unknown_enterprise(creds.workspace.id.0.to_string()),
            }),
            orgs: Mutex::new(crate::orgs::Orgs::default()),
            interactions: crate::interact::SentTokens::default(),
        });
        let provider = SlackProvider {
            ws: creds.workspace.clone(),
            caps,
            sh: sh.clone(),
        };
        let team_id = creds.workspace.id.0.clone();
        let handle = rt.clone();
        rt.spawn(async move {
            run(sh, creds, team_id, ws, recorder, handle).await;
        });
        provider
    }
}

impl SlackProvider {
    /// Refreshes the cached name, icon and organisation in the account index
    /// once, in the background, over this provider's own client (same pool and
    /// rate limiter). One attempt; a failure is ignored.
    pub(crate) fn spawn_account_refresh(
        &self,
        accounts_path: std::path::PathBuf,
        rt: &tokio::runtime::Handle,
    ) {
        let sh = self.sh.clone();
        let ws = self.ws.clone();
        rt.spawn(async move {
            let _ = crate::factory::refresh_account(&accounts_path, &ws, &sh.client).await;
        });
    }
}

fn unreachable_client(
    creds: &WorkspaceCredentials,
    cfg: ClientConfig,
    recorder: &Option<Arc<redact::record::Recorder>>,
) -> WebClient {
    // `WebClient::new` only fails when the HTTP stack cannot be built.
    let (token, cookie) = dup_secrets(creds);
    let client = WebClient::new(cfg, token, cookie).expect("http client");
    match recorder {
        Some(r) => client.with_recorder(r.clone()),
        None => client,
    }
}

/// Background task: resolve the build version, open the socket, pump events.
async fn run(
    sh: Arc<Shared>,
    creds: WorkspaceCredentials,
    team_id: String,
    ws: WsOptions,
    recorder: Option<Arc<redact::record::Recorder>>,
    rt: tokio::runtime::Handle,
) {
    let version = match sh.client.build_version().await {
        Ok(Some(v)) => v,
        Ok(None) => FALLBACK_AGENT_VERSION.to_string(),
        Err(e) if e.is_auth() => {
            sh.expire();
            return;
        }
        Err(_) => FALLBACK_AGENT_VERSION.to_string(),
    };
    let (token, cookie) = dup_secrets(&creds);
    let mut built = ClientBuilt::new(team_id, token, sh.client.clone(), version);
    if let Some(b) = ws.base {
        built.base = b;
    }
    let mut conn = ConnConfig::new(cookie);
    conn.recorder = recorder;
    if let Some(f) = &ws.conn {
        f(&mut conn);
    }
    drop(creds);
    let (handle, rx) = spawn(conn, Arc::new(built), &rt);
    sh.store_realtime(handle);
    pump(sh, rx).await;
}

async fn pump(sh: Arc<Shared>, mut rx: mpsc::Receiver<ConnEvent>) {
    while let Some(ev) = rx.recv().await {
        match ev {
            ConnEvent::Connected { reconnect } => {
                sh.emit(ProviderEvent::Connected { reconnect });
                sh.send_presence();
                // Asked on every connect, never on a timer.
                let sh = sh.clone();
                tokio::spawn(async move { sh.refresh_session_expiry().await });
                // Catch-up after a reconnect is planned by `domain::sync`, driven
                // by the `Connected { reconnect: true }` event.
            }
            ConnEvent::Event(e) => {
                if let SlackEvent::Message { message, .. } = &e {
                    sh.note_bot(message);
                }
                if let SlackEvent::FileShared { file_id, .. } | SlackEvent::FileChange { file_id } =
                    &e
                {
                    if sh.files_pending.lock().unwrap().insert(file_id.clone()) {
                        let (sh, id) = (sh.clone(), file_id.clone());
                        tokio::spawn(async move { sh.refresh_file(&id).await });
                    }
                    continue;
                }
                if let SlackEvent::PrefChange { name, .. } = &e {
                    if NOTIFY_PREF_NAMES.contains(&name.as_str())
                        && !sh.prefs_pending.swap(true, Ordering::SeqCst)
                    {
                        let sh = sh.clone();
                        tokio::spawn(async move { sh.refresh_notify_prefs().await });
                    }
                    continue;
                }
                if let SlackEvent::UserChange { user } = &e
                    && !user.id.is_empty()
                {
                    let m = sh.map_member((**user).clone());
                    let id = m.id.clone();
                    sh.emit(ProviderEvent::MemberUpdated(m));
                    sh.emit(ProviderEvent::ProfileChanged(id));
                    continue;
                }
                if let Some(change) = sh.draft_event(&e) {
                    if let Some(ev) = change {
                        sh.emit(ev);
                    }
                    continue;
                }
                if !sh.interactions.admits(&e) {
                    continue;
                }
                let section = crate::sections::change_of(&mut sh.section_order.lock().unwrap(), &e);
                if let Some(change) = section {
                    if let Some(c) = change {
                        sh.emit(ProviderEvent::SectionChanged(c));
                    }
                    continue;
                }
                // The self DND frame may omit the user: it is the signed-in one.
                let e = match e {
                    SlackEvent::DndUpdated { user, dnd } if user.is_empty() => {
                        SlackEvent::DndUpdated {
                            user: sh.self_user.clone(),
                            dnd,
                        }
                    }
                    e => e,
                };
                for pe in map_events_as(e, Some(sh.self_user.as_str())) {
                    match pe {
                        ProviderEvent::MessagePosted(m) => {
                            sh.emit_posted(m);
                        }
                        ProviderEvent::MessageUpdated(m) => {
                            sh.index_files(&m);
                            sh.emit(ProviderEvent::MessageUpdated(m));
                        }
                        ProviderEvent::MessageDeleted(id) => {
                            sh.forget_message(&id);
                            sh.emit(ProviderEvent::MessageDeleted(id));
                        }
                        other => sh.emit(other),
                    }
                }
            }
            ConnEvent::Disconnected { reason } => {
                // Cause, fresh or resumed URL and uptime; never a URL, token or id.
                log::info!("realtime lost: {reason}");
                sh.emit(ProviderEvent::Disconnected)
            }
            ConnEvent::AuthExpired => {
                sh.expire();
                return;
            }
        }
    }
}

/// A secure, http-only session cookie for the call surface on the workspace host.
fn surface_cookie(name: &str, value: &str) -> SurfaceCookie {
    SurfaceCookie {
        name: Arc::from(name),
        value: SecretText::new(value.to_string()),
        domain: Arc::from(".slack.com"),
        path: Arc::from("/"),
        secure: true,
        http_only: true,
    }
}

/// The provider's media-service capability as the neutral one the call window reads.
fn media_capability(c: slack_api::Capability) -> MediaCapability {
    match c {
        slack_api::Capability::None => MediaCapability::None,
        slack_api::Capability::Receive => MediaCapability::Receive,
        slack_api::Capability::Send => MediaCapability::Send,
        slack_api::Capability::SendReceive => MediaCapability::SendReceive,
    }
}

/// Adds a member's names to the lookup: the id maps to the display name, else the real
/// name, else the handle (never the raw id); the handle maps to the display or real name,
/// else to itself.
fn index_member_names(names: &mut HashMap<String, Arc<str>>, m: &domain::Member) {
    if let Some(display) = [&m.display_name, &m.real_name, &m.handle]
        .into_iter()
        .find(|n| !n.is_empty())
    {
        names.insert(m.id.0.to_string(), display.clone());
    }
    if !m.handle.is_empty() {
        let hd = [&m.display_name, &m.real_name]
            .into_iter()
            .find(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| Arc::from(m.handle.to_string()));
        names.insert(m.handle.to_string(), hd);
    }
}

fn names_of(members: &[domain::Member]) -> HashMap<String, Arc<str>> {
    members
        .iter()
        .filter_map(|m| {
            // Display name, else real name, else handle; never the raw id.
            [&m.display_name, &m.real_name, &m.handle]
                .into_iter()
                .find(|n| !n.is_empty())
                .map(|n| (m.id.0.to_string(), n.clone()))
        })
        .collect()
}

/// Custom emoji with aliases followed to their image; an alias of a standard
/// emoji (or a broken chain) has no image and is dropped.
fn resolve_emoji(raw: &std::collections::BTreeMap<String, String>) -> Vec<CustomEmoji> {
    const MAX_ALIAS_DEPTH: usize = 5;
    raw.iter()
        .filter_map(|(name, value)| {
            let mut v = value.as_str();
            for _ in 0..MAX_ALIAS_DEPTH {
                match v.strip_prefix("alias:") {
                    Some(target) => v = raw.get(target)?.as_str(),
                    None => {
                        return Some(CustomEmoji {
                            shortcode: Arc::from(name.as_str()),
                            image: domain::ImageRef::Provider(RemoteUrl(Arc::from(v))),
                        });
                    }
                }
            }
            None
        })
        .collect()
}

fn bot_icon(i: &slack_api::types::BotIcons) -> Option<domain::ImageRef> {
    crate::map::avatar_ref([
        i.image_72.as_deref(),
        i.image_48.as_deref(),
        i.image_36.as_deref(),
    ])
}

/// A bot as a member: it has no profile, only the name it posts under.
fn bot_member(id: &str, name: &str, icon: Option<domain::ImageRef>) -> domain::Member {
    domain::Member {
        id: user_id(id),
        display_name: Arc::from(name),
        real_name: Arc::from(name),
        handle: Arc::from(""),
        is_bot: true,
        deleted: false,
        status: None,
        title: None,
        tz: None,
        avatar: domain::Avatar::new(icon.clone(), icon),
        external: false,
        org: None,
        details: None,
        ext: domain::ProviderExt::none(),
    }
}

impl SlackProvider {
    /// `users.info` per user id and `bots.info` per bot id (`B...`), at most
    /// [`MEMBER_LOOKUP_CONCURRENCY`] in flight; the shared limiter paces them.
    /// Ids that fail to resolve are left out; when every id failed the first
    /// error is returned so the caller can tell transient from permanent.
    async fn member_one(&self, id: String) -> Result<domain::Member, ApiError> {
        if id.starts_with('B') {
            self.sh
                .client
                .bots_info(&id)
                .await
                .map(|b| bot_member(&id, &b.name, bot_icon(&b.icons)))
        } else {
            let u = self.sh.client.users_info(&id).await?;
            Ok(self.sh.map_member(u))
        }
    }

    async fn do_members(&self, ids: &[UserId]) -> Result<Vec<domain::Member>, ProviderError> {
        let lookups: Vec<_> = ids
            .iter()
            .map(|u| u.0.to_string())
            .map(|id| Box::pin(self.member_one(id)) as futures::future::BoxFuture<'_, _>)
            .collect();
        let results: Vec<_> = futures::stream::iter(lookups)
            .buffered(MEMBER_LOOKUP_CONCURRENCY)
            .collect()
            .await;
        let mut found = Vec::new();
        let mut first_err = None;
        for r in results {
            match r {
                Ok(m) => found.push(m),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        match (found.is_empty(), first_err) {
            (true, Some(e)) => Err(self.sh.fail(&e)),
            _ => Ok(found),
        }
    }

    fn page(&self, c: &ConversationId, p: slack_api::HistoryPage) -> HistoryPage {
        let me = Some(self.sh.self_user.as_str());
        p.messages.iter().for_each(|m| self.sh.note_bot(m));
        let messages: Vec<Message> = p
            .messages
            .into_iter()
            .map(|m| map_message_as(&c.0, m, me))
            .collect();
        messages.iter().for_each(|m| self.sh.index_files(m));
        HistoryPage {
            messages,
            has_more: p.has_more,
            thread_read: None,
        }
    }

    /// External upload flow, then the message that shares the files. The message
    /// comes from `shares` in `files.info`; it can lag the upload briefly.
    async fn share_files(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: &[Upload],
        text: Option<String>,
        id: ClientMsgId,
    ) -> Result<Message, ProviderError> {
        if files.iter().any(|u| u.clip.is_some()) {
            return self.share_clips(c, thread, files, text, id).await;
        }
        let paths: Vec<(slack_api::UploadContent<'_>, &str, Option<&str>)> = files
            .iter()
            .map(|u| {
                let content = match &u.source {
                    domain::UploadSource::Path(p) => slack_api::UploadContent::Path(p),
                    domain::UploadSource::Bytes(b) => slack_api::UploadContent::Bytes(b),
                };
                (content, &*u.name, u.filetype.as_deref())
            })
            .collect();
        let done = self
            .sh
            .client
            .upload_contents(
                &c.0,
                thread.as_ref().map(|t| &*t.0),
                &paths,
                text.as_deref(),
            )
            .await
            .or_fail(&self.sh)?;
        let mut infos = Vec::new();
        let mut ts = None;
        for attempt in 0..UPLOAD_SHARE_TRIES {
            infos.clear();
            for f in &done {
                infos.push(self.sh.client.files_info(&f.id).await.or_fail(&self.sh)?);
            }
            ts = infos.iter().find_map(|f| f.share_ts(&c.0));
            if ts.is_some() {
                break;
            }
            if attempt + 1 < UPLOAD_SHARE_TRIES {
                tokio::time::sleep(UPLOAD_SHARE_DELAY).await;
            }
        }
        let ts = ts.ok_or_else(|| {
            ProviderError::Localized(i18n::LocalizedText::new(
                "slack",
                "error-upload-not-visible",
            ))
        })?;
        let raw = slack_api::Message {
            r#type: "message".into(),
            ts,
            user: Some(self.sh.self_user.clone()),
            text: text.unwrap_or_default(),
            thread_ts: thread.map(|t| t.0.to_string()),
            ..Default::default()
        };
        let mut m = map_message_as(&c.0, raw, Some(&self.sh.self_user));
        m.files = infos.iter().map(map_file).collect();
        m.client_msg_id = Some(id);
        self.sh.index_files(&m);
        Ok(m)
    }

    /// The web client's clip flow for a batch with a recorded clip: the share reply
    /// carries the message ts, so only the file details come from `files.info`.
    async fn share_clips(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: &[Upload],
        text: Option<String>,
        id: ClientMsgId,
    ) -> Result<Message, ProviderError> {
        let parts: Vec<slack_api::ClipFile<'_>> = files
            .iter()
            .map(|u| slack_api::ClipFile {
                content: match &u.source {
                    domain::UploadSource::Path(p) => slack_api::UploadContent::Path(p),
                    domain::UploadSource::Bytes(b) => slack_api::UploadContent::Bytes(b),
                },
                name: &u.name,
                mime: &u.mime,
                subtype: u.clip.map(|k| match k {
                    domain::ClipKind::Audio => "slack_audio",
                    domain::ClipKind::Video => "slack_video",
                }),
            })
            .collect();
        // The share carries the caption only as blocks; text `outgoing` cannot map
        // faithfully goes as one literal text element so it is never dropped.
        let blocks = text
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(caption_blocks);
        let blocks = blocks.as_deref();
        let shared = self
            .sh
            .client
            .upload_clips(&c.0, thread.as_ref().map(|t| &*t.0), &parts, blocks, &id.0)
            .await
            .or_fail(&self.sh)?;
        let mut infos = Vec::new();
        for f in &shared.file_ids {
            infos.push(self.sh.client.files_info(f).await.or_fail(&self.sh)?);
        }
        let raw = slack_api::Message {
            r#type: "message".into(),
            ts: shared.ts,
            user: Some(self.sh.self_user.clone()),
            text: text.unwrap_or_default(),
            thread_ts: thread.map(|t| t.0.to_string()),
            ..Default::default()
        };
        let mut m = map_message_as(&c.0, raw, Some(&self.sh.self_user));
        m.files = infos.iter().map(map_file).collect();
        m.client_msg_id = Some(id);
        self.sh.index_files(&m);
        Ok(m)
    }

    async fn post(
        &self,
        c: &ConversationId,
        text: &str,
        thread: Option<&MessageTs>,
        broadcast: bool,
        id: ClientMsgId,
    ) -> Result<Message, ProviderError> {
        let started = std::time::Instant::now();
        let out = slack_markup::outgoing(text);
        let blocks = out.blocks.as_deref();
        let posted = match thread {
            Some(t) => {
                self.sh
                    .client
                    .post_reply(&c.0, &t.0, &out.text, blocks, broadcast, &id.0)
                    .await
            }
            None => {
                self.sh
                    .client
                    .post_message(&c.0, &out.text, blocks, None, &id.0)
                    .await
            }
        }
        .inspect(|_| log::debug!("send answered in {} ms", started.elapsed().as_millis()))
        .or_fail(&self.sh)?;
        let mut m = posted.message;
        if m.ts.is_empty() {
            m.ts = posted.ts;
        }
        let channel = if posted.channel.is_empty() {
            &*c.0
        } else {
            posted.channel.as_str()
        };
        let mut d = map_message_as(channel, m, Some(&self.sh.self_user));
        d.client_msg_id = Some(id);
        Ok(d)
    }
}

impl SlackProvider {
    /// An error of a profile or photo write: the errors Slack sends for a refused value or
    /// image are not-allowed (the write is final), `too_large` is too large.
    fn profile_fail(&self, e: &ApiError) -> ProviderError {
        match e {
            ApiError::Slack { error, .. } if error == "too_large" => ProviderError::TooLarge,
            ApiError::Slack { error, .. }
                if matches!(
                    error.as_str(),
                    "not_allowed"
                        | "bad_image"
                        | "too_many_frames"
                        | "invalid_profile"
                        | "profile_set_failed"
                        | "cant_update_profile"
                ) || error.starts_with("profile_") =>
            {
                ProviderError::NotAllowed(error.clone())
            }
            _ => self.sh.fail(e),
        }
    }
}

impl SlackProvider {
    /// `not_found` on complete or delete means the reminder is already gone: a not-allowed
    /// error, which the domain settles by reloading the list rather than rolling back.
    fn reminder_fail(&self, e: &ApiError) -> ProviderError {
        match e {
            ApiError::Slack { error, .. } if error == "not_found" => {
                ProviderError::NotAllowed(error.clone())
            }
            _ => self.sh.fail(e),
        }
    }
}

impl SlackProvider {
    /// Builds the huddle's display name without a network call, from cached
    /// conversation facts.
    pub(crate) fn call_title(&self, c: &domain::ConversationId) -> Arc<str> {
        let convs = self.sh.conversations.lock().unwrap();
        let members = self.sh.member_names.lock().unwrap();
        call_title_from_maps(&convs, &members, c)
    }
}

pub(crate) fn call_title_from_maps(
    convs: &HashMap<String, CachedConversation>,
    members: &HashMap<String, Arc<str>>,
    c: &domain::ConversationId,
) -> Arc<str> {
    let Some(conv) = convs.get(c.0.as_ref()) else {
        return Arc::from("");
    };
    match conv.kind {
        domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
            if conv.name.is_empty() {
                Arc::from("")
            } else {
                Arc::from(format!("#{}", conv.name))
            }
        }
        domain::ConversationKind::Direct => {
            if !conv.name.is_empty() {
                conv.name.clone()
            } else {
                conv.peer
                    .as_ref()
                    .and_then(|p| members.get(p).cloned())
                    .unwrap_or_default()
            }
        }
        domain::ConversationKind::Group => {
            let mut names: Vec<Arc<str>> = Vec::new();
            for h in &conv.participants {
                if let Some(d) = members.get(h) {
                    names.push(d.clone());
                } else {
                    names.push(Arc::from(h.as_str()));
                }
            }
            if names.is_empty() {
                for id in &conv.member_ids {
                    if let Some(d) = members.get(id) {
                        names.push(d.clone());
                    }
                }
            }
            Arc::from(names.join(", "))
        }
    }
}

/// The user id inside a call attendee's external user id: the id itself, or
/// the part of three ids joined by `-` (the first starts with `T`) that is a
/// user id (`U` or `W` then letters and digits).
pub fn user_in_call_external_id(external: &str) -> Option<&str> {
    let is_user = |p: &str| {
        p.len() > 1 && p.starts_with(['U', 'W']) && p.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    external.split('-').find(|p| is_user(p))
}

impl ChatProvider for SlackProvider {
    fn workspace(&self) -> &WorkspaceKey {
        &self.ws
    }

    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn bootstrap(&self) -> BoxFuture<'_, Result<Bootstrap, ProviderError>> {
        Box::pin(async move {
            let client = &self.sh.client;
            // The directory is paged and rate limited (background tier), so a
            // big workspace takes minutes. Bootstrap waits only for the first
            // pages; the rest arrive later as member updates.
            let (head_tx, head_rx) = futures::channel::oneshot::channel();
            tokio::spawn(self.sh.clone().load_users(head_tx));
            let users = async {
                head_rx
                    .await
                    .unwrap_or_else(|_| Err(ApiError::Transport("user list task ended".into())))
            };
            let (boot, counts, users) = futures::join!(client.user_boot(), client.counts(), users);
            let boot = boot.or_fail(&self.sh)?;
            let counts = counts.or_fail(&self.sh)?;
            let users = users.or_fail(&self.sh)?;
            *self.sh.home.lock().unwrap() = crate::map::Home::new(
                self.ws.id.0.to_string(),
                boot.team.enterprise_id.clone().filter(|e| !e.is_empty()),
            );
            let members: Vec<_> = users.into_iter().map(|u| self.sh.map_member(u)).collect();
            let names = names_of(&members);
            let by_id: HashMap<&str, &slack_api::ChannelCount> = counts
                .channels
                .iter()
                .chain(&counts.mpims)
                .chain(&counts.ims)
                .map(|c| (c.id.as_str(), c))
                .collect();
            let lookup = |u: &str| names.get(u).cloned();
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            // `client.userBoot` sometimes carries no conversations (or only a
            // hint of them); the documented list endpoint is the fallback.
            let listed = if boot.channels.is_empty() {
                let mut out = Vec::new();
                let mut pages = std::pin::pin!(client.users_conversations(
                    "public_channel,private_channel,mpim,im",
                    Priority::Visible
                ));
                while let Some(p) = pages.next().await {
                    out.extend(p.or_fail(&self.sh)?);
                }
                // Boot may still carry the DMs; do not list them twice.
                let dms: HashSet<&str> = boot.ims.iter().map(|i| i.id.as_str()).collect();
                out.retain(|c| !dms.contains(c.id.as_str()));
                out
            } else {
                Vec::new()
            };
            let listed_count = listed.len();
            let mut conversations: Vec<_> = boot
                .channels
                .iter()
                .chain(&boot.ims)
                .chain(&listed)
                .map(|c| {
                    let count = by_id.get(c.id.as_str()).copied();
                    let mut conv = map_conversation(c, count, &lookup);
                    conv.thread_mentions = thread_mentions_of(&counts.threads, &c.id);
                    if let Some(open) = group_dm_fallback_open(c, count, now_secs) {
                        conv.is_open = open;
                    }
                    conv
                })
                .collect();
            // `client.userBoot` lists only the user's own conversations and
            // omits `is_member`, so its channels would otherwise be hidden.
            for c in &mut conversations[..boot.channels.len()] {
                c.is_member = true;
            }
            // users.conversations omits is_member; every entry is a membership.
            let from = conversations.len() - listed_count;
            for c in &mut conversations[from..] {
                c.is_member = true;
            }
            // Cache conversation facts and member display names so huddle titles
            // can be built without a network call.
            {
                let mut mn = self.sh.member_names.lock().unwrap();
                for m in &members {
                    index_member_names(&mut mn, m);
                }
            }
            {
                for conv in &conversations {
                    self.sh.cache_conversation(conv);
                }
            }

            Ok(Bootstrap {
                self_user: domain::UserId(Arc::from(boot.self_user.id.as_str())),
                workspace_name: Arc::from(boot.team.name.as_str()),
                conversations,
                members,
            })
        })
    }

    fn history(
        &self,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            let p = self
                .sh
                .client
                .conversations_history(
                    &c.0,
                    before.as_ref().map(|t| &*t.0),
                    None,
                    limit,
                    Priority::Visible,
                )
                .await
                .or_fail(&self.sh)?;
            Ok(self.page(&c, p))
        })
    }

    fn send(
        &self,
        c: &ConversationId,
        text: &str,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let (c, text) = (c.clone(), text.to_string());
        Box::pin(async move { self.post(&c, &text, thread.as_ref(), false, id).await })
    }

    fn edit(&self, id: &MessageId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, text) = (id.clone(), text.to_string());
        Box::pin(async move {
            let out = slack_markup::outgoing(&text);
            self.sh
                .client
                .update_message(
                    &id.conversation.0,
                    &id.ts.0,
                    &out.text,
                    out.blocks.as_deref(),
                )
                .await
                .or_fail(&self.sh)
        })
    }

    fn delete(&self, id: &MessageId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            self.sh
                .client
                .delete_message(&id.conversation.0, &id.ts.0)
                .await
                .or_fail(&self.sh)
        })
    }

    fn delete_file(&self, file: &FileId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let file = file.clone();
        Box::pin(async move { self.sh.client.files_delete(&file.0).await.or_fail(&self.sh) })
    }

    fn mark_read(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, ts) = (c.clone(), ts.clone());
        Box::pin(async move {
            self.sh
                .client
                .mark_read(&c.0, &ts.0)
                .await
                .or_fail(&self.sh)
        })
    }

    fn events(&self) -> BoxStream<'static, ProviderEvent> {
        // The first stream starts at provider start so no early event is missed.
        let rx = self
            .sh
            .first_rx
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| self.sh.tx.subscribe());
        event_stream(rx)
    }

    fn history_between(
        &self,
        c: &ConversationId,
        after: MessageTs,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            let p = self
                .sh
                .client
                .conversations_history(
                    &c.0,
                    before.as_ref().map(|t| &*t.0),
                    Some(&after.0),
                    limit,
                    Priority::Visible,
                )
                .await
                .or_fail(&self.sh)?;
            Ok(self.page(&c, p))
        })
    }

    fn replies(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let (c, root) = (c.clone(), root.clone());
        Box::pin(async move {
            let p = self
                .sh
                .client
                .conversations_replies(
                    &c.0,
                    &root.0,
                    after.as_ref().map(|t| &*t.0),
                    limit,
                    None,
                    Priority::Visible,
                )
                .await
                .or_fail(&self.sh)?;
            // The root, present on the first page only, carries the user's
            // read cursor when they follow the thread.
            let read = p
                .messages
                .iter()
                .find(|m| m.ts == *root.0)
                .and_then(|m| m.last_read.as_deref())
                .map(|t| MessageTs(t.into()));
            let mut page = self.page(&c, p);
            page.thread_read = read;
            Ok(page)
        })
    }

    fn reply(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        text: &str,
        broadcast: bool,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let (c, root, text) = (c.clone(), root.clone(), text.to_string());
        Box::pin(async move { self.post(&c, &text, Some(&root), broadcast, id).await })
    }

    fn react(
        &self,
        id: &MessageId,
        emoji: &EmojiRef,
        add: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        let name = slack_markup::slack_emoji_name(emoji);
        Box::pin(async move {
            let (c, ts) = (&id.conversation.0, &id.ts.0);
            let r = if add {
                self.sh.client.add_reaction(c, ts, &name).await
            } else {
                self.sh.client.remove_reaction(c, ts, &name).await
            };
            r.or_fail(&self.sh)
        })
    }

    fn schedule(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        text: &str,
        post_at: i64,
    ) -> BoxFuture<'_, Result<ScheduledMessage, ProviderError>> {
        let (c, text) = (c.clone(), text.to_string());
        Box::pin(async move {
            let out = slack_markup::outgoing(&text);
            let r = self
                .sh
                .client
                .schedule_message(
                    &c.0,
                    &out.text,
                    out.blocks.as_deref(),
                    post_at,
                    thread.as_ref().map(|t| &*t.0),
                )
                .await
                .or_fail(&self.sh)?;
            map_scheduled(r)
                .ok_or_else(|| ProviderError::Other("scheduled message without id".into()))
        })
    }

    fn scheduled(&self) -> BoxFuture<'_, Result<Vec<ScheduledMessage>, ProviderError>> {
        Box::pin(async move {
            let mut out = Vec::new();
            let mut cursor: Option<String> = None;
            // Bounded so a server that never ends the cursor chain cannot loop forever.
            for page_no in 0..MAX_SCHEDULED_PAGES {
                let (page, next) = self
                    .sh
                    .client
                    .scheduled_list(cursor.as_deref())
                    .await
                    .or_fail(&self.sh)?;
                out.extend(page.into_iter().filter_map(map_scheduled));
                match next {
                    Some(n) => {
                        if page_no + 1 == MAX_SCHEDULED_PAGES {
                            log::warn!(
                                "scheduled message list truncated after {MAX_SCHEDULED_PAGES} pages"
                            );
                        }
                        cursor = Some(n);
                    }
                    None => break,
                }
            }
            Ok(out)
        })
    }

    fn delete_scheduled(&self, s: &ScheduledMessage) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, id) = (s.conversation.clone(), s.id.clone());
        Box::pin(async move {
            self.sh
                .client
                .delete_scheduled(&c.0, &id.0)
                .await
                .or_fail(&self.sh)
        })
    }

    fn message(&self, id: &MessageId) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            let m = self
                .sh
                .client
                .message_get(&id.conversation.0, &id.ts.0)
                .await
                .or_fail(&self.sh)?
                .ok_or_else(|| ProviderError::NotAllowed("message_not_found".into()))?;
            self.sh.note_bot(&m);
            let d = map_message_as(&id.conversation.0, m, Some(&self.sh.self_user));
            self.sh.index_files(&d);
            Ok(d)
        })
    }

    /// `conversations.info` for a channel the app does not hold (a live change
    /// came first): the answer maps like any conversation and is cached.
    fn conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<domain::Conversation, ProviderError>> {
        let id = c.0.to_string();
        Box::pin(async move {
            let raw = self
                .sh
                .client
                .conversations_info(&id)
                .await
                .or_fail(&self.sh)?;
            let conv = map_conversation(&raw, None, &|_| None);
            self.sh.cache_conversation(&conv);
            Ok(conv)
        })
    }

    /// `conversations.info`: an explicit `is_member: false` on a public
    /// channel, or `channel_not_found` (a deleted channel, or a private one the
    /// user was removed from). Kept: a missing `is_member`, an archived
    /// channel, a private channel that answers, and a channel not known to be unshared
    /// (Slack Connect, org) that is not found, whose visibility can differ.
    fn conversation_gone(
        &self,
        c: &domain::Conversation,
    ) -> BoxFuture<'_, Result<bool, ProviderError>> {
        let id = c.id.0.to_string();
        // Only a row known not to be shared trusts `channel_not_found`.
        let unshared = c
            .ext
            .get::<crate::ext::SlackConversationExt>()
            .is_some_and(|e| e.shared == Some(false));
        Box::pin(async move {
            match self.sh.client.conversation_status(&id).await {
                Ok(raw) => Ok(raw.is_member == Some(false)
                    && !raw.is_archived
                    && !raw.is_private
                    && !raw.is_group),
                Err(ApiError::Slack { error, .. }) if error == "channel_not_found" => Ok(unshared),
                Err(e) => Err(self.sh.fail(&e)),
            }
        })
    }

    fn pins(&self, c: &ConversationId) -> BoxFuture<'_, Result<Vec<Pin>, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            let all = self.sh.client.pins_list(&c.0).await.or_fail(&self.sh)?;
            Ok(all.into_iter().map(|p| map_pin(&c.0, p)).collect())
        })
    }

    /// `already_pinned` and `no_pin` are the state the caller asked for.
    fn set_pinned(&self, id: &MessageId, pinned: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            let (c, ts) = (&*id.conversation.0, &*id.ts.0);
            let r = if pinned {
                self.sh.client.pins_add(c, ts).await
            } else {
                self.sh.client.pins_remove(c, ts).await
            };
            match r {
                Err(ApiError::Slack { error, .. })
                    if error == if pinned { "already_pinned" } else { "no_pin" } =>
                {
                    Ok(())
                }
                r => r.or_fail(&self.sh),
            }
        })
    }

    fn bookmarks(&self, c: &ConversationId) -> BoxFuture<'_, Result<Vec<Bookmark>, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            let all = self
                .sh
                .client
                .bookmarks_list(&c.0)
                .await
                .or_fail(&self.sh)?;
            Ok(all.into_iter().map(map_bookmark).collect())
        })
    }

    fn add_bookmark(
        &self,
        c: &ConversationId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        let (c, title, link) = (c.clone(), title.to_string(), link.to_string());
        Box::pin(async move {
            let b = self
                .sh
                .client
                .bookmarks_add(&c.0, &title, &link)
                .await
                .or_fail(&self.sh)?;
            Ok(map_bookmark(b))
        })
    }

    fn edit_bookmark(
        &self,
        c: &ConversationId,
        id: &BookmarkId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        let (c, id, title, link) = (c.clone(), id.clone(), title.to_string(), link.to_string());
        Box::pin(async move {
            let b = self
                .sh
                .client
                .bookmarks_edit(&c.0, &id.0, &title, &link)
                .await
                .or_fail(&self.sh)?;
            Ok(map_bookmark(b))
        })
    }

    fn remove_bookmark(
        &self,
        c: &ConversationId,
        id: &BookmarkId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, id) = (c.clone(), id.clone());
        Box::pin(async move {
            self.sh
                .client
                .bookmarks_remove(&c.0, &id.0)
                .await
                .or_fail(&self.sh)
        })
    }

    fn saved(
        &self,
        filter: SavedFilter,
        cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<SavedItem>, ProviderError>> {
        // The Later view lists to-do and completed items; the archive is a different filter.
        let wire = match filter {
            SavedFilter::Active | SavedFilter::InProgress | SavedFilter::Completed => {
                "todo_with_completed"
            }
            SavedFilter::Archived => "saved_with_archived",
        };
        Box::pin(async move {
            // One wire filter covers several tabs, so a page can come back
            // short or empty: read on until an item fits, at most
            // `SAVED_READS` requests per call.
            let mut cursor: Option<String> = cursor.as_deref().map(str::to_owned);
            let mut items = Vec::new();
            for _ in 0..SAVED_READS {
                let p = self
                    .sh
                    .client
                    .saved_list(wire, cursor.as_deref())
                    .await
                    .or_fail(&self.sh)?;
                items.extend(
                    p.items
                        .into_iter()
                        .map(map_saved)
                        .filter(|i| filter.admits(i)),
                );
                cursor = p.next;
                if !items.is_empty() || cursor.is_none() {
                    break;
                }
            }
            Ok(Page {
                items,
                next: cursor.map(|c| Arc::from(c.as_str())),
            })
        })
    }

    fn activity(
        &self,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<ActivityItem>, ProviderError>> {
        // One page: the web client asks for 20 items and was not seen to ask for more, so the
        // cursor is ignored and there is never a next page.
        Box::pin(async move {
            let raw = self.sh.client.activity_feed().await.or_fail(&self.sh)?;
            Ok(Page {
                items: raw.into_iter().filter_map(map_activity).collect(),
                next: None,
            })
        })
    }

    fn mark_activity_read(&self, item: &ActivityItem) -> BoxFuture<'_, Result<(), ProviderError>> {
        // Keys are `<type>-<channel>-<ts>`; Slack's types use `_`, never `-`.
        let key = item.key.to_string();
        let kind = key.split('-').next().unwrap_or_default().to_string();
        let feed_ts = item.at.0.to_string();
        Box::pin(async move {
            self.sh
                .client
                .activity_mark_read(&key, &kind, &feed_ts)
                .await
                .or_fail(&self.sh)
        })
    }

    fn update_saved(
        &self,
        id: &MessageId,
        change: SavedChange,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            let (c, ts) = (&*id.conversation.0, &*id.ts.0);
            let update = slack_api::SavedUpdate {
                done: change.done,
                // `0` clears the due date.
                due: change.due.map(|d| d.unwrap_or(0)),
                archived: change.archived,
            };
            self.sh
                .client
                .saved_update(c, ts, update)
                .await
                .or_fail(&self.sh)
        })
    }

    fn set_saved(&self, id: &MessageId, saved: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            let (c, ts) = (&*id.conversation.0, &*id.ts.0);
            let r = if saved {
                self.sh.client.saved_add(c, ts).await
            } else {
                self.sh.client.saved_remove(c, ts).await
            };
            r.or_fail(&self.sh)
        })
    }

    fn set_thread_followed(
        &self,
        root: &MessageId,
        follow: bool,
        last_read: Option<&MessageTs>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let root = root.clone();
        let known = last_read.map(|t| t.0.to_string());
        Box::pin(async move {
            let (c, ts) = (&*root.conversation.0, &*root.ts.0);
            let client = &self.sh.client;
            // The read cursor: the one the store knows, else the subscription's (as the web
            // client reads it), else the thread ts. An unfollow does not fail on the read.
            let last_read = match known {
                Some(t) => t,
                None => match client.thread_subscription(c, ts).await {
                    Ok(t) => t.unwrap_or_else(|| ts.to_owned()),
                    Err(_) if !follow => ts.to_owned(),
                    Err(e) => return Err(self.sh.fail(&e)),
                },
            };
            let r = if follow {
                client.follow_thread(c, ts, &last_read).await
            } else {
                client.unfollow_thread(c, ts, &last_read).await
            };
            r.or_fail(&self.sh)
        })
    }

    fn thread_inbox(
        &self,
        cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<InboxThread>, ProviderError>> {
        Box::pin(async move {
            let p = self
                .sh
                .client
                .inbox_list(cursor.as_deref())
                .await
                .or_fail(&self.sh)?;
            let me = self.sh.self_user.as_str();
            Ok(Page {
                items: p.threads.into_iter().map(|t| map_inbox(t, me)).collect(),
                next: p.next.map(|c| Arc::from(c.as_str())),
            })
        })
    }

    fn reminders(&self) -> BoxFuture<'_, Result<Vec<Reminder>, ProviderError>> {
        Box::pin(async move {
            let mut out = Vec::new();
            let mut cursor: Option<String> = None;
            let mut truncated = false;
            for n in 0..reminders::LIST_MAX_PAGES {
                let page = self
                    .sh
                    .client
                    .later_list(cursor.as_deref())
                    .await
                    .or_fail(&self.sh)?;
                out.extend(
                    page.items
                        .iter()
                        .filter_map(|i| reminders::map_item(i, &self.sh.self_user)),
                );
                match page.next {
                    Some(_) if n + 1 == reminders::LIST_MAX_PAGES => truncated = true,
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            if truncated {
                log::warn!(
                    "reminders list cut after {} pages; older items are not shown",
                    reminders::LIST_MAX_PAGES
                );
            }
            Ok(out)
        })
    }

    fn add_reminder(
        &self,
        text: &str,
        _when: &str,
        due: Option<&domain::Due>,
        user: Option<&UserId>,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        let (text, due, user) = (text.to_string(), due.copied(), user.cloned());
        Box::pin(async move {
            // Slack's Later keeps neither repeating reminders nor reminders for someone else.
            let Some(due) = due else {
                return Err(ProviderError::Other(
                    "the reminder time could not be read".into(),
                ));
            };
            if due.recurring || user.as_ref().is_some_and(|u| *u.0 != *self.sh.self_user) {
                return Err(ProviderError::NotAllowed("later_reminder_kind".into()));
            }
            let client_id = uuid::Uuid::new_v4().to_string();
            let it = self
                .sh
                .client
                .later_add_reminder(&text, due.at, &client_id)
                .await
                .or_fail(&self.sh)?;
            reminders::map_item(&it, &self.sh.self_user)
                .ok_or_else(|| ProviderError::Other("no reminder in the response".into()))
        })
    }

    fn remind_message(
        &self,
        id: &MessageId,
        due: i64,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            let (channel, ts) = (id.conversation.0.as_ref(), id.ts.0.as_ref());
            let client = &self.sh.client;
            let it = match client.later_add_message(channel, ts, due).await {
                Ok(it) => it,
                // Saved already: set the date on the existing item. Any other
                // refusal (auth, a channel that is gone, ...) is the answer.
                Err(ApiError::Slack { ref error, .. }) if reminders::already_saved(error) => client
                    .later_set_due(LaterTarget::Message { channel, ts }, due)
                    .await
                    .or_fail(&self.sh)?,
                Err(e) => return Err(self.sh.fail(&e)),
            };
            reminders::map_item(&it, &self.sh.self_user)
                .ok_or_else(|| ProviderError::Other("no reminder in the response".into()))
        })
    }

    fn snooze_reminder(
        &self,
        id: &ReminderId,
        until: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let key = reminders::Key::decode(id);
        Box::pin(async move {
            let key = key?;
            // Not captured: the date set as a due date reopens the item (saved.md).
            self.sh
                .client
                .later_set_due(key.target(), until)
                .await
                .map(|_| ())
                .map_err(|e| self.reminder_fail(&e))
        })
    }

    fn complete_reminder(&self, id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let key = reminders::Key::decode(id);
        Box::pin(async move {
            let key = key?;
            self.sh
                .client
                .later_complete(key.target())
                .await
                .map(|_| ())
                .map_err(|e| self.reminder_fail(&e))
        })
    }

    fn delete_reminder(&self, id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let key = reminders::Key::decode(id);
        Box::pin(async move {
            let key = key?;
            let client = &self.sh.client;
            // A message stays in Later; only its reminder (the date) goes.
            if key.message() {
                client
                    .later_set_due(key.target(), 0)
                    .await
                    .map(|_| ())
                    .map_err(|e| self.reminder_fail(&e))
            } else {
                client
                    .later_delete(key.target())
                    .await
                    .map_err(|e| self.reminder_fail(&e))
            }
        })
    }

    fn profile(&self, u: &UserId) -> BoxFuture<'_, Result<Profile, ProviderError>> {
        let u = u.clone();
        Box::pin(async move {
            if u.0.is_empty() {
                return Err(ProviderError::Other("empty user id".into()));
            }
            let raw = self.sh.client.profile_get(&u.0).await.or_fail(&self.sh)?;
            Ok(map_profile(raw))
        })
    }

    fn set_status(&self, s: Option<Status>) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            let (text, emoji, expires) = match &s {
                None => (String::new(), String::new(), 0),
                Some(s) => (
                    s.text.to_string(),
                    s.emoji.as_ref().map_or_else(String::new, |e| {
                        format!(":{}:", slack_markup::slack_emoji_name(e))
                    }),
                    s.expires.unwrap_or(0),
                ),
            };
            self.sh
                .client
                .profile_set_status(&text, &emoji, expires)
                .await
                .or_fail(&self.sh)
        })
    }

    fn profile_fields(&self) -> BoxFuture<'_, Result<Vec<domain::ProfileFieldDef>, ProviderError>> {
        Box::pin(async move {
            let defs = self
                .sh
                .client
                .team_profile_fields()
                .await
                .or_fail(&self.sh)?;
            Ok(defs
                .into_iter()
                .map(|d| domain::ProfileFieldDef {
                    id: Arc::from(d.id),
                    label: Arc::from(d.label),
                    hint: Arc::from(d.hint),
                })
                .collect())
        })
    }

    fn set_profile(&self, e: domain::ProfileEdit) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            let s = |v: Option<Arc<str>>| v.map(|v| v.to_string());
            let raw = slack_api::ProfileEditRaw {
                display_name: s(e.display_name),
                real_name: s(e.real_name),
                title: s(e.title),
                pronouns: s(e.pronouns),
                fields: e
                    .fields
                    .into_iter()
                    .map(|(id, v)| (id.to_string(), v.to_string()))
                    .collect(),
            };
            self.sh
                .client
                .profile_set(&raw)
                .await
                .map_err(|e| self.profile_fail(&e))
        })
    }

    fn set_photo(&self, path: std::path::PathBuf) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            let bad = |what: &str| ProviderError::NotAllowed(what.to_string());
            // One bounded read: the limit is enforced on the bytes read, not
            // on a length asked of the file system beforehand.
            use tokio::io::AsyncReadExt;
            let file = tokio::fs::File::open(&path)
                .await
                .map_err(|e| ProviderError::Other(e.to_string()))?;
            let mut bytes = Vec::new();
            file.take(crate::photo::MAX_PHOTO_BYTES + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| ProviderError::Other(e.to_string()))?;
            if bytes.len() as u64 > crate::photo::MAX_PHOTO_BYTES {
                return Err(ProviderError::TooLarge);
            }
            let (format, w, h) = crate::photo::sniff(&bytes).ok_or_else(|| bad("bad_image"))?;
            if w == 0 || h == 0 {
                return Err(bad("bad_image"));
            }
            let (x, y, side) = crate::photo::centre_square(w, h);
            let name = format!("photo.{}", format.extension());
            let id = self
                .sh
                .client
                .prepare_photo(bytes, &name, format.mime())
                .await
                .map_err(|e| self.profile_fail(&e))?;
            if id.is_empty() {
                return Err(bad("bad_photo_id"));
            }
            self.sh
                .client
                .set_photo(&id, x, y, side)
                .await
                .map_err(|e| self.profile_fail(&e))
        })
    }

    fn remove_photo(&self) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            self.sh
                .client
                .delete_photo()
                .await
                .map_err(|e| self.profile_fail(&e))
        })
    }

    fn set_presence(&self, p: PresenceSetting) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            let mode = match p {
                PresenceSetting::Auto => PresenceMode::Auto,
                PresenceSetting::Away => PresenceMode::Away,
            };
            self.sh.client.set_presence(mode).await.or_fail(&self.sh)
        })
    }

    /// `presence_sub` for the people on screen (and a query for their current
    /// state); resent after a reconnect. The shape is in `realtime.md`.
    fn watch_presence(&self, users: &[UserId]) -> BoxFuture<'_, Result<(), ProviderError>> {
        let ids: Vec<String> = users.iter().map(|u| u.0.to_string()).collect();
        Box::pin(async move {
            *self.sh.presence_ids.lock().unwrap() = ids;
            self.sh.send_presence();
            Ok(())
        })
    }

    /// `conversations.open`: the direct message with `user`, created when new.
    fn open_direct(
        &self,
        user: &UserId,
    ) -> BoxFuture<'_, Result<domain::Conversation, ProviderError>> {
        let user = user.clone();
        Box::pin(async move {
            let raw = self
                .sh
                .client
                .conversations_open(&user.0)
                .await
                .or_fail(&self.sh)?;
            let mut c = map_conversation(&raw, None, &|_| None);
            c.kind = ConversationKind::Direct;
            c.peer = Some(user);
            c.is_open = true;
            // The reply may lack `is_im`; the user is in their own DM.
            c.is_member = true;
            self.sh.cache_conversation(&c);
            Ok(c)
        })
    }

    /// `conversations.open` with several people: the group conversation,
    /// created when new (the same people answer the same one).
    fn open_group(
        &self,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<domain::Conversation, ProviderError>> {
        let users: Vec<String> = users.iter().map(|u| u.0.to_string()).collect();
        Box::pin(async move {
            let ids: Vec<&str> = users.iter().map(String::as_str).collect();
            let raw = self
                .sh
                .client
                .conversations_open_group(&ids)
                .await
                .or_fail(&self.sh)?;
            let mut c = map_conversation(&raw, None, &|_| None);
            c.kind = ConversationKind::Group;
            c.is_open = true;
            c.is_member = true;
            self.sh.cache_conversation(&c);
            Ok(c)
        })
    }

    /// `conversations.close`: hides a direct or group conversation.
    fn close_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.0.to_string();
        Box::pin(async move {
            self.sh
                .client
                .close_conversation(&c)
                .await
                .or_fail(&self.sh)
        })
    }

    fn dnd(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        Box::pin(async move {
            let d = self.sh.client.dnd_info().await.or_fail(&self.sh)?;
            Ok(map_dnd(&d))
        })
    }

    fn dnd_users(
        &self,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<HashMap<UserId, DndStatus>, ProviderError>> {
        let mut ids: Vec<String> = Vec::new();
        for u in users {
            let id = u.0.to_string();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Box::pin(async move {
            if ids.len() > DND_USERS_MAX {
                return Err(ProviderError::Other(format!(
                    "at most {DND_USERS_MAX} users per do-not-disturb lookup"
                )));
            }
            let got = self.sh.client.dnd_team_info(&ids).await.or_fail(&self.sh)?;
            Ok(got
                .into_iter()
                .map(|(u, d)| (UserId(Arc::from(u.as_str())), map_dnd(&d)))
                .collect())
        })
    }

    fn snooze(&self, minutes: u32) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        Box::pin(async move {
            let snoozed = self
                .sh
                .client
                .dnd_set_snooze(minutes)
                .await
                .or_fail(&self.sh)?;
            // The snooze answer carries no schedule: read the whole state for the reducer.
            let mut full = self.sh.client.dnd_info().await.or_fail(&self.sh)?;
            full.snooze_enabled = snoozed.snooze_enabled;
            full.snooze_endtime = snoozed.snooze_endtime;
            Ok(map_dnd(&full))
        })
    }

    fn end_snooze(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        Box::pin(async move {
            match self.sh.client.dnd_end_snooze().await {
                Ok(_) => {}
                // Already ended (here or on another device): the goal holds.
                Err(ApiError::Slack { ref error, .. }) if error == "snooze_not_active" => {}
                Err(e) => return Err(self.sh.fail(&e)),
            }
            let d = self.sh.client.dnd_info().await.or_fail(&self.sh)?;
            Ok(map_dnd(&d))
        })
    }

    fn notify_prefs(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, ConversationPrefs>, ProviderError>> {
        Box::pin(async move {
            let raw = self.sh.client.prefs_get().await.or_fail(&self.sh)?;
            self.sh
                .emit(ProviderEvent::NotifyKeywordsChanged(map_keywords(&raw)));
            Ok(map_notify_prefs(&raw))
        })
    }

    fn set_notify_prefs(
        &self,
        c: &ConversationId,
        p: ConversationPrefs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            let _serial = self.sh.prefs_write.lock().await;
            // The reply lists only conversations with overrides (a mute kept in the older
            // `muted_channels` list is missing), so it is not emitted as a snapshot: the write is
            // echoed by a `pref_change` frame, whose refresh reads the full prefs.
            self.sh
                .client
                .prefs_set_notifications(&c.0, level_value(p.level), p.muted)
                .await
                .map(drop)
                .or_fail(&self.sh)
        })
    }

    fn mark_thread_read(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, root, ts) = (c.clone(), root.clone(), ts.clone());
        Box::pin(async move {
            self.sh
                .client
                .mark_thread(&c.0, &root.0, &ts.0)
                .await
                .or_fail(&self.sh)
        })
    }

    fn counts(&self) -> BoxFuture<'_, Result<Vec<ConversationCounts>, ProviderError>> {
        Box::pin(async move {
            let c = self.sh.client.counts().await.or_fail(&self.sh)?;
            Ok(c.channels
                .iter()
                .chain(&c.mpims)
                .chain(&c.ims)
                .map(|k| map_counts(k, &c.threads))
                .collect())
        })
    }

    fn custom_emoji(&self) -> BoxFuture<'_, Result<Vec<CustomEmoji>, ProviderError>> {
        Box::pin(async move {
            let raw = self.sh.client.emoji_list().await.or_fail(&self.sh)?;
            Ok(resolve_emoji(&raw))
        })
    }

    fn user_groups(&self) -> BoxFuture<'_, Result<Vec<domain::UserGroup>, ProviderError>> {
        Box::pin(async move {
            let raw = self.sh.client.usergroups_list().await.or_fail(&self.sh)?;
            let me = self.sh.self_user.as_str();
            Ok(raw
                .into_iter()
                .map(|g| domain::UserGroup {
                    is_member: g.users.iter().any(|u| u == me),
                    id: g.id.into(),
                    handle: g.handle.into(),
                    name: g.name.into(),
                    member_count: g.user_count,
                    description: g.description.into(),
                })
                .collect())
        })
    }

    /// A list is a file: its schema and views come from `files.info`, its rows from
    /// `lists.records.list`.
    fn list(&self, file: &FileId) -> BoxFuture<'_, Result<ListDoc, ProviderError>> {
        let file = file.clone();
        Box::pin(async move {
            let (info, (records, truncated)) = futures::try_join!(
                self.sh.client.list_info(&file.0),
                self.sh.client.list_records(&file.0, MAX_LIST_ROWS),
            )
            .or_fail(&self.sh)?;
            Ok(crate::lists::map_list(&file, &info, &records, truncated))
        })
    }

    fn user_group_members(&self, id: &str) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        let id = id.to_string();
        Box::pin(async move {
            let raw = self
                .sh
                .client
                .usergroups_users_list(&id)
                .await
                .or_fail(&self.sh)?;
            Ok(raw.into_iter().map(|u| UserId(u.into())).collect())
        })
    }

    fn canvas(
        &self,
        file: &domain::FileId,
    ) -> BoxFuture<'_, Result<domain::Canvas, ProviderError>> {
        let id = file.clone();
        Box::pin(async move {
            // The canvas body is the HTML download, which a rich canvas can
            // make large: capped at 4 MiB.
            const MAX_CANVAS_BYTES: u64 = 4 * 1024 * 1024;
            let info = self.sh.client.files_info(&id.0).await.or_fail(&self.sh)?;
            let url = info
                .url_private_download
                .as_deref()
                .or(info.url_private.as_deref())
                .ok_or_else(|| ProviderError::Other("canvas has no download".into()))?;
            let bytes = self
                .sh
                .client
                .fetch_private(url, MAX_CANVAS_BYTES)
                .await
                .or_fail(&self.sh)?;
            let body = slack_markup::canvas_to_rich(&String::from_utf8_lossy(&bytes));
            let title = info
                .title
                .as_deref()
                .filter(|t| !t.is_empty())
                .or(info.name.as_deref())
                .unwrap_or("");
            Ok(domain::Canvas {
                id,
                title: title.into(),
                body,
                web_url: info.permalink.as_deref().map(Into::into),
            })
        })
    }

    fn conversation_canvas(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Option<domain::FileId>, ProviderError>> {
        let id = c.0.to_string();
        Box::pin(async move {
            let file = self
                .sh
                .client
                .conversation_canvas_file(&id)
                .await
                .or_fail(&self.sh)?;
            Ok(file.map(|f| domain::FileId(f.into())))
        })
    }

    fn fetch(&self, url: &RemoteUrl, max: u64) -> BoxFuture<'_, Result<Vec<u8>, ProviderError>> {
        let url = url.clone();
        Box::pin(async move {
            self.sh
                .client
                .fetch_private(&url.0, max)
                .await
                .or_fail(&self.sh)
        })
    }

    fn download(
        &self,
        url: &RemoteUrl,
        dest: &std::path::Path,
    ) -> BoxFuture<'_, Result<u64, ProviderError>> {
        let (url, dest) = (url.clone(), dest.to_path_buf());
        Box::pin(async move {
            self.sh
                .client
                .download_to(&url.0, &dest)
                .await
                .or_fail(&self.sh)
        })
    }

    fn upload(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: Vec<Upload>,
        text: Option<&str>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        // The comment goes as plain mrkdwn: no blocks, so no underline marker.
        let (c, text) = (c.clone(), text.map(|t| slack_markup::outgoing(t).text));
        Box::pin(async move { self.share_files(&c, thread, &files, text, id).await })
    }

    fn search_messages(
        &self,
        q: &domain::SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<domain::Page<domain::MessageHit>, ProviderError>> {
        let q = q.clone();
        Box::pin(async move { self.do_search_messages(&q, cursor, limit).await })
    }

    fn search_files(
        &self,
        q: &domain::SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<domain::Page<domain::FileHit>, ProviderError>> {
        let q = q.clone();
        Box::pin(async move { self.do_search_files(&q, cursor, limit).await })
    }

    fn list_files(
        &self,
        q: &domain::FileListQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<domain::Page<domain::FileHit>, ProviderError>> {
        let q = q.clone();
        Box::pin(async move { self.do_list_files(&q, cursor, limit).await })
    }

    fn search_people(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<domain::Member>, ProviderError>> {
        let text = text.to_string();
        Box::pin(async move { self.do_search_people(&text, limit).await })
    }

    fn members(&self, ids: &[UserId]) -> BoxFuture<'_, Result<Vec<domain::Member>, ProviderError>> {
        let ids = ids.to_vec();
        Box::pin(async move { self.do_members(&ids).await })
    }

    fn search_conversations(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<domain::Conversation>, ProviderError>> {
        let text = text.to_string();
        Box::pin(async move { self.do_search_conversations(&text, limit).await })
    }

    fn create_channel(
        &self,
        name: &str,
        private: bool,
    ) -> BoxFuture<'_, Result<domain::Conversation, ProviderError>> {
        let name = name.to_string();
        Box::pin(async move { self.do_create_channel(&name, private).await })
    }

    fn browse_channels(
        &self,
        query: &str,
        cursor: Option<Arc<str>>,
        limit: u32,
        archived: bool,
    ) -> BoxFuture<'_, Result<domain::Page<domain::Conversation>, ProviderError>> {
        let query = query.to_string();
        Box::pin(async move { self.do_browse(&query, cursor, limit, archived).await })
    }

    fn join_conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<domain::Conversation, ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_join(&c).await })
    }

    fn send_me(&self, c: &ConversationId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, out) = (c.clone(), slack_markup::outgoing(text));
        Box::pin(async move {
            self.sh
                .client
                .me_command(
                    &c.0,
                    &self.ws.id.0,
                    &out.text,
                    out.blocks.as_deref(),
                    &client_token(),
                )
                .await
                .or_fail(&self.sh)
        })
    }

    fn forward(
        &self,
        m: &MessageId,
        to: &ConversationId,
        note: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (m, to) = (m.clone(), to.clone());
        // An empty note sends no blocks; a note goes out as rich text like a message.
        // Text the blocks cannot carry faithfully goes as one plain text element.
        let blocks = (!note.trim().is_empty()).then(|| {
            let out = slack_markup::outgoing(note);
            out.blocks.unwrap_or_else(|| {
                serde_json::json!([{
                    "type": "rich_text",
                    "elements": [{
                        "type": "rich_text_section",
                        "elements": [{ "type": "text", "text": out.text }],
                    }],
                }])
                .to_string()
            })
        });
        Box::pin(async move {
            self.sh
                .client
                .share_message(
                    &m.conversation.0,
                    &m.ts.0,
                    &to.0,
                    blocks.as_deref(),
                    &uuid::Uuid::new_v4().to_string(),
                )
                .await
                .or_fail(&self.sh)
        })
    }

    fn app_commands(&self) -> BoxFuture<'_, Result<Vec<domain::AppCommand>, ProviderError>> {
        Box::pin(async move {
            let raw = self.sh.client.commands_list().await.or_fail(&self.sh)?;
            Ok(raw
                .into_iter()
                .map(|c| domain::AppCommand {
                    name: c.name,
                    description: c.desc,
                    usage: c.usage,
                    app: c.app_name,
                    key: c.app,
                })
                .collect())
        })
    }

    fn run_app_command(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
        cmd: &domain::AppCommand,
        text: &str,
    ) -> BoxFuture<'_, Result<(), domain::AppCommandError>> {
        use domain::AppCommandError as E;
        use slack_api::AppCommandFailure as F;
        let (c, thread, cmd) = (c.clone(), thread.map(|t| t.0.to_string()), cmd.clone());
        let out = slack_markup::outgoing(text);
        Box::pin(async move {
            let blocks = out
                .blocks
                .unwrap_or_else(|| slack_api::plain_blocks(&out.text));
            self.sh
                .client
                .app_command(
                    &c.0,
                    &self.ws.id.0,
                    &cmd.name,
                    &cmd.key,
                    &blocks,
                    thread.as_deref(),
                    &self.sh.sent_token(),
                )
                .await
                .map_err(|f| match f {
                    F::NoAnswer => E::NoAnswer,
                    F::NotInThreads => E::NotInThreads,
                    F::Unknown => E::Unknown,
                    F::Api(e) => E::Provider(self.sh.fail(&e)),
                })
        })
    }

    fn press_control(
        &self,
        msg: &MessageId,
        control: &domain::ControlRef,
        input: &domain::ControlInput,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (msg, control, input) = (msg.clone(), control.clone(), input.clone());
        Box::pin(async move {
            if let Some(p) =
                crate::interact::attachment_press(&control, &input, &msg, &self.ws.id.0)?
            {
                let token = self.sh.sent_token();
                return self
                    .sh
                    .client
                    .attachment_action(&slack_api::AttachmentAction {
                        payload: &p.payload,
                        service_id: &p.service_id,
                        app_id: p.app_id.as_deref(),
                        bot_user_id: p.bot_user_id.as_deref(),
                        client_token: &token,
                    })
                    .await
                    .or_fail(&self.sh);
            }
            let p = crate::interact::press(&control, &input)?;
            let token = self.sh.sent_token();
            self.sh
                .client
                .block_actions(&slack_api::BlockAction {
                    service_id: &p.service_id,
                    service_team_id: p.service_team_id.as_deref().unwrap_or(&self.ws.id.0),
                    element: &control.payload,
                    block_id: &control.block_id,
                    selected_option: p.selected_option.as_deref(),
                    selected_date: p.selected_date.as_deref(),
                    container: &control.container,
                    channel_id: &msg.conversation.0,
                    message_ts: &msg.ts.0,
                    is_ephemeral: false,
                    client_token: &token,
                })
                .await
                .or_fail(&self.sh)
        })
    }

    fn submit_form(
        &self,
        form: &domain::FormId,
        values: &[domain::FormValue],
    ) -> BoxFuture<'_, Result<domain::FormOutcome, ProviderError>> {
        let form = form.clone();
        let view = self.sh.interactions.view(&form.0);
        let state = crate::interact::state_json(values, view.as_ref());
        Box::pin(async move {
            let r = self
                .sh
                .client
                .views_submit(&form.0, &state, &self.sh.sent_token())
                .await
                .or_fail(&self.sh)?;
            if let Some(v) = r.view.as_deref() {
                self.sh.interactions.remember_view(v.get());
            }
            Ok(crate::interact::outcome(r))
        })
    }

    fn app_shortcuts(&self) -> BoxFuture<'_, Result<Vec<domain::AppShortcut>, ProviderError>> {
        Box::pin(async move {
            let apps = self.sh.client.app_commands().await.or_fail(&self.sh)?;
            Ok(crate::interact::map_shortcuts(apps))
        })
    }

    fn run_shortcut(
        &self,
        shortcut: &domain::AppShortcut,
        conversation: &ConversationId,
        message: Option<&MessageId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (shortcut, conversation, message) =
            (shortcut.clone(), conversation.clone(), message.cloned());
        Box::pin(async move {
            let (context, team, reason) = match (shortcut.scope, &message) {
                (domain::ShortcutScope::Message, Some(m)) => (
                    serde_json::json!({ "channel_id": &*conversation.0, "message_ts": &*m.ts.0 }),
                    None,
                    "message-shortcuts-menu",
                ),
                (domain::ShortcutScope::Message, None) => {
                    return Err(ProviderError::Other(
                        "message shortcut without a message".into(),
                    ));
                }
                (domain::ShortcutScope::Global, _) => (
                    serde_json::json!({ "channel_id": &*conversation.0 }),
                    Some(&*self.ws.id.0),
                    "command-autocomplete-menu",
                ),
            };
            self.sh
                .client
                .apps_actions_execute(
                    &shortcut.id,
                    &shortcut.app_id,
                    team,
                    &context.to_string(),
                    &self.sh.sent_token(),
                    reason,
                )
                .await
                .or_fail(&self.sh)
        })
    }

    fn leave_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_admin(AdminOp::Leave(&c.0)).await })
    }

    fn archive_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_admin(AdminOp::Archive(&c.0)).await })
    }

    fn unarchive_conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_admin(AdminOp::Unarchive(&c.0)).await })
    }

    fn rename_conversation(
        &self,
        c: &ConversationId,
        name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, name) = (c.clone(), name.to_string());
        Box::pin(async move { self.do_admin(AdminOp::Rename(&c.0, &name)).await })
    }

    fn set_topic(
        &self,
        c: &ConversationId,
        topic: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, topic) = (c.clone(), topic.to_string());
        Box::pin(async move { self.do_admin(AdminOp::Topic(&c.0, &topic)).await })
    }

    fn set_purpose(
        &self,
        c: &ConversationId,
        purpose: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, purpose) = (c.clone(), purpose.to_string());
        Box::pin(async move { self.do_admin(AdminOp::Purpose(&c.0, &purpose)).await })
    }

    fn invite(
        &self,
        c: &ConversationId,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<domain::InviteReport, ProviderError>> {
        let (c, users) = (c.clone(), users.to_vec());
        Box::pin(async move { self.do_invite(&c.0, &users).await })
    }

    fn remove_member(
        &self,
        c: &ConversationId,
        user: &UserId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, user) = (c.clone(), user.clone());
        Box::pin(async move { self.do_admin(AdminOp::Kick(&c.0, &user.0)).await })
    }

    fn conversation_members(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_channel_members(&c.0).await })
    }

    fn check_channel_name(&self, typed: &str) -> domain::ChannelName {
        crate::channel_admin::check_channel_name(typed)
    }

    fn set_conversation_starred(
        &self,
        c: &ConversationId,
        starred: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        Box::pin(async move { self.do_admin(AdminOp::Star(&c.0, starred)).await })
    }

    fn starred_conversations(&self) -> BoxFuture<'_, Result<Vec<ConversationId>, ProviderError>> {
        self.do_starred_conversations()
    }

    fn sidebar_sections(&self) -> BoxFuture<'_, Result<Vec<domain::RemoteSection>, ProviderError>> {
        self.do_sidebar_sections()
    }

    fn drafts(&self) -> BoxFuture<'_, Result<Vec<domain::RemoteDraft>, ProviderError>> {
        self.do_drafts()
    }

    fn put_draft(
        &self,
        key: &domain::DraftKey,
        text: Option<&str>,
        edited: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.do_put_draft(key, text, edited)
    }

    fn create_section(
        &self,
        name: &str,
        before: Option<&domain::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<domain::RemoteSectionId, ProviderError>> {
        self.do_create_section(name, before)
    }

    fn rename_section(
        &self,
        id: &domain::RemoteSectionId,
        name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.do_rename_section(id, name)
    }

    fn move_section(
        &self,
        id: &domain::RemoteSectionId,
        before: Option<&domain::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.do_move_section(id, before)
    }

    fn delete_section(
        &self,
        id: &domain::RemoteSectionId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.do_delete_section(id)
    }

    fn move_section_conversation(
        &self,
        c: &ConversationId,
        from: Option<&domain::RemoteSectionId>,
        to: Option<&domain::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.do_move_section_conversation(c, from, to)
    }

    fn live_calls(&self) -> BoxFuture<'_, Result<Vec<LiveCall>, ProviderError>> {
        Box::pin(async move {
            let rooms = self
                .sh
                .client
                .huddles_list(&self.ws.id.0, Priority::Visible)
                .await
                .or_fail(&self.sh)?;
            Ok(rooms.iter().filter_map(map_room).collect())
        })
    }

    fn decline_live_call(
        &self,
        c: &ConversationId,
        id: &LiveCallId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, id) = (c.clone(), id.clone());
        Box::pin(async move {
            self.sh
                .client
                .rooms_invite_response(&c.0, &id.0, "decline")
                .await
                .or_fail(&self.sh)
        })
    }

    fn invite_to_live_call(
        &self,
        c: &ConversationId,
        _id: &LiveCallId,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<domain::InviteReport, ProviderError>> {
        let (c, users) = (c.clone(), users.to_vec());
        Box::pin(async move { self.do_invite_to_live_call(&c.0, &users).await })
    }

    fn live_call_url(&self, c: &ConversationId) -> Option<String> {
        slack_auth::webview::huddle_url(&self.ws.id.0, &c.0).map(String::from)
    }

    fn call_attendee_user(&self, external_user_id: &str) -> Option<UserId> {
        user_in_call_external_id(external_user_id).map(|u| UserId(u.into()))
    }

    fn app_url(&self, c: &ConversationId) -> Option<String> {
        // The huddle URL's id checks apply, so a malformed id builds nothing.
        let u = slack_auth::webview::huddle_url(&self.ws.id.0, &c.0)?;
        Some(u.as_str().replacen("/huddle/", "/client/", 1))
    }

    fn call_surface(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<CallSurface, ProviderError>> {
        let ws = self.ws.clone();
        let client = self.sh.client.clone();
        let c = c.clone();
        let title = self.call_title(&c);
        Box::pin(async move {
            let url = slack_auth::webview::huddle_url(&ws.id.0, &c.0)
                .ok_or_else(|| ProviderError::Other("malformed conversation id".into()))?;
            let cookie = client.session_cookie();
            let mut cookies = vec![surface_cookie("d", cookie.d_value())];
            if let Some(ds) = cookie.d_s_value() {
                cookies.push(surface_cookie("d-s", ds));
            }
            let suffixes: Arc<[Arc<str>]> =
                Arc::from([Arc::from(slack_auth::webview::CALL_HOST_SUFFIX)]);
            let signed_out_paths: Arc<[Arc<str>]> = slack_auth::webview::CALL_SIGNED_OUT_PATHS
                .iter()
                .copied()
                .map(Arc::from)
                .collect();
            #[cfg(target_os = "macos")]
            let user_agent = Some(Arc::from(slack_auth::webview::safari_user_agent(
                slack_auth::webview::os_major(),
            )));
            #[cfg(not(target_os = "macos"))]
            let user_agent = Some(Arc::from(slack_auth::webview::safari_user_agent(26)));
            Ok(CallSurface {
                url: Arc::from(url.as_str()),
                title,
                cookies,
                allowed_host_suffixes: suffixes,
                signed_out_paths,
                user_agent,
            })
        })
    }

    fn native_call_join(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            // The huddle URL's id checks apply, so a malformed id sends nothing.
            slack_auth::webview::huddle_url(&self.ws.id.0, &c.0)
                .ok_or_else(|| ProviderError::Other("malformed conversation id".into()))?;
            let j = self.sh.client.rooms_join(&c.0).await.or_fail(&self.sh)?;
            Ok(native_join(j, &self.sh.self_user))
        })
    }

    /// Starting a huddle is `rooms.join` with the web client's Start reason; the
    /// answer is the new huddle's join, like a join.
    fn native_call_start(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        let c = c.clone();
        Box::pin(async move {
            slack_auth::webview::huddle_url(&self.ws.id.0, &c.0)
                .ok_or_else(|| ProviderError::Other("malformed conversation id".into()))?;
            let j = self.sh.client.rooms_start(&c.0).await.or_fail(&self.sh)?;
            Ok(native_join(j, &self.sh.self_user))
        })
    }

    fn web_url(&self, id: &MessageId) -> Option<String> {
        ts_opt(&id.ts.0)?;
        Some(format!(
            "{}/archives/{}/p{}",
            self.sh.origin,
            id.conversation.0,
            id.ts.0.replace('.', "")
        ))
    }

    /// The channel's web client page (`/archives/<id>`), the link the web
    /// client's own Copy link gives a conversation.
    fn conversation_web_url(&self, c: &ConversationId) -> Option<String> {
        (!c.0.is_empty()).then(|| format!("{}/archives/{}", self.sh.origin, c.0))
    }

    fn web_origin(&self) -> Option<String> {
        Some(self.sh.origin.clone())
    }

    fn reconnect_now(&self) {
        self.sh.retry_realtime();
    }

    /// `user_typing` on the session socket; dropped while it is down. The
    /// `thread_ts` field is unverified (realtime.md).
    fn typing(&self, conversation: &ConversationId, thread: Option<&MessageTs>) {
        if let Some(h) = self.sh.realtime.lock().unwrap().as_ref() {
            h.send(Outgoing::Typing {
                id: h.next_id(),
                channel: conversation.0.to_string(),
                thread_ts: thread.map(|t| t.0.to_string()),
            });
        }
    }
}

pub(crate) fn ext_codec() -> Arc<dyn ExtCodec> {
    ext::codec()
}

pub(crate) fn content_parser() -> Arc<dyn ContentParser> {
    ext::parser()
}

/// `None` for an entry without an id (it could not be deleted or matched later).
fn map_scheduled(r: slack_api::ScheduledRaw) -> Option<ScheduledMessage> {
    if r.id.is_empty() {
        return None;
    }
    Some(ScheduledMessage {
        id: ScheduleId(r.id.into()),
        conversation: ConversationId(r.channel_id.as_str().into()),
        thread: r.thread_ts.map(|t| MessageTs(t.as_str().into())),
        text: r.text.into(),
        post_at: r.post_at,
    })
}

/// When the session ends (Unix seconds) given the warning read at `now`.
fn expires_at(w: slack_api::SessionWarning, now: i64) -> Option<i64> {
    w.minutes().map(|m| now + i64::from(m) * 60)
}

/// Events from the broadcast; a lagged receiver lost events, so it yields a
/// reconnect-style `Connected` and the domain resyncs.
fn event_stream(rx: broadcast::Receiver<ProviderEvent>) -> BoxStream<'static, ProviderEvent> {
    futures::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Ok(e) => Some((e, rx)),
            Err(broadcast::error::RecvError::Lagged(_)) => {
                Some((ProviderEvent::Connected { reconnect: true }, rx))
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    })
    .boxed()
}

/// The neutral native join from a `rooms.join` answer (join or start).
fn native_join(j: slack_api::RoomsJoin, me: &str) -> NativeCallJoin {
    let gestures = j.room_id.as_deref().map(|room| {
        Arc::new(crate::call_gestures::SlackGestureCodec::new(
            room,
            me,
            &j.attendee_id,
        )) as Arc<dyn domain::CallGestureCodec>
    });
    NativeCallJoin {
        meeting_id: Arc::from(j.meeting_id),
        attendee_id: Arc::from(j.attendee_id),
        external_user_id: Arc::from(j.external_user_id),
        join_token: SecretText::new(j.join_token.expose()),
        signaling_url: Arc::from(j.signaling_url),
        audio_host_url: Arc::from(j.audio_host_url),
        video: media_capability(j.video),
        content: media_capability(j.content),
        turn_control_url: j.turn_control_url.map(Arc::from),
        gestures,
    }
}

/// The caption of a clip share as `rich_text` blocks. The share carries the caption
/// only as blocks, so text `outgoing` cannot map faithfully (a date, an unknown
/// command) goes as one literal text element instead of being dropped.
fn caption_blocks(text: &str) -> String {
    let out = slack_markup::outgoing(text);
    out.blocks.unwrap_or_else(|| {
        serde_json::json!([{
            "type": "rich_text",
            "elements": [{
                "type": "rich_text_section",
                "elements": [{ "type": "text", "text": out.text }],
            }],
        }])
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lagged_receiver_yields_reconnect() {
        let (tx, rx) = broadcast::channel(2);
        for _ in 0..5 {
            tx.send(ProviderEvent::Disconnected).unwrap();
        }
        let mut s = event_stream(rx);
        assert!(matches!(
            s.next().await,
            Some(ProviderEvent::Connected { reconnect: true })
        ));
        assert!(matches!(s.next().await, Some(ProviderEvent::Disconnected)));
    }

    #[test]
    fn clip_caption_blocks_keep_text_outgoing_cannot_map() {
        let b: serde_json::Value =
            serde_json::from_str(&super::caption_blocks("see <!date^1700000000^{date}|x>"))
                .unwrap();
        assert_eq!(b[0]["type"], "rich_text");
        let text = b[0]["elements"][0]["elements"][0]["text"].as_str().unwrap();
        assert!(text.contains("<!date^1700000000"));
    }

    #[test]
    fn clip_caption_blocks_use_rich_text_for_plain_text() {
        let b: serde_json::Value =
            serde_json::from_str(&super::caption_blocks("clip notes")).unwrap();
        assert_eq!(b[0]["type"], "rich_text");
    }
}

#[cfg(test)]
mod call_title_tests {
    use super::*;
    use domain::{ConversationId, ConversationKind};

    fn conv(
        kind: ConversationKind,
        name: &str,
        peer: Option<&str>,
        member_ids: &[&str],
        participants: &[&str],
    ) -> CachedConversation {
        CachedConversation {
            kind,
            name: Arc::from(name),
            peer: peer.map(str::to_owned),
            member_ids: member_ids.iter().map(|s| (*s).to_owned()).collect(),
            participants: participants.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn channel_gives_hash_name() {
        let mut convs = HashMap::new();
        convs.insert(
            "C1".to_owned(),
            conv(ConversationKind::Channel, "general", None, &[], &[]),
        );
        let members = HashMap::new();
        assert_eq!(
            &*call_title_from_maps(&convs, &members, &ConversationId(Arc::from("C1"))),
            "#general"
        );
    }

    #[test]
    fn dm_resolved_through_peer() {
        let mut convs = HashMap::new();
        convs.insert(
            "D1".to_owned(),
            conv(ConversationKind::Direct, "", Some("U2"), &[], &[]),
        );
        let mut members = HashMap::new();
        members.insert("U2".to_owned(), Arc::from("Bob B"));
        assert_eq!(
            &*call_title_from_maps(&convs, &members, &ConversationId(Arc::from("D1"))),
            "Bob B"
        );
    }

    #[test]
    fn group_from_participants() {
        let mut convs = HashMap::new();
        convs.insert(
            "G1".to_owned(),
            conv(
                ConversationKind::Group,
                "mpdm-a--b-1",
                None,
                &[],
                &["alice", "bob"],
            ),
        );
        let mut members = HashMap::new();
        members.insert("alice".to_owned(), Arc::from("Alice A"));
        members.insert("bob".to_owned(), Arc::from("Bob B"));
        assert_eq!(
            &*call_title_from_maps(&convs, &members, &ConversationId(Arc::from("G1"))),
            "Alice A, Bob B"
        );
    }

    #[test]
    fn unknown_conversation_gives_empty() {
        let convs = HashMap::new();
        let members = HashMap::new();
        assert_eq!(
            &*call_title_from_maps(&convs, &members, &ConversationId(Arc::from("C404"))),
            ""
        );
    }

    #[test]
    fn dm_peer_not_cached_gives_empty() {
        let mut convs = HashMap::new();
        convs.insert(
            "D1".to_owned(),
            conv(ConversationKind::Direct, "", Some("U2"), &[], &[]),
        );
        let members = HashMap::new();
        assert_eq!(
            &*call_title_from_maps(&convs, &members, &ConversationId(Arc::from("D1"))),
            ""
        );
    }
}
