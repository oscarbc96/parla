use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use web_time::Instant;

use settings::WorkspaceKey;

use crate::caps::Capabilities;
use crate::collections::CollectionsBook;
use crate::dnd_logic::NotifyBook;
use crate::ids::ClientMsgId;
use crate::ids::{ConversationId, UserId};
use crate::ids::{MessageId, MessageTs};
use crate::live_call::LiveCall;
use crate::live_calls_logic::{LiveCallLoad, Ring, RingClock};
use crate::model::{Conversation, Member, Message};
use crate::outbox::OutboxItem;
use crate::people::{ConversationPrefs, DndStatus, PresenceSetting, Profile};
use crate::profiles::ProfileBook;
use crate::reactions::CustomEmoji;
use crate::reminder::{Reminder, ReminderId};
use crate::saved::{Bookmark, InboxThread, Pin, SavedItem};
use crate::schedule::{LocalSchedule, ScheduledMessage};
use crate::scheduling::SchedBook;
use crate::search::Page;
use crate::threads::ThreadWindow;
use crate::unread::Focus;
use crate::window::MessageWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Online,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Valid,
    Expired,
}

/// How long before the session ends the "ends soon" warning shows (2 hours).
pub const SESSION_EXPIRY_LEAD_SECS: i64 = 2 * 60 * 60;

#[derive(Clone, Debug)]
pub struct WorkspaceState {
    pub workspace: WorkspaceKey,
    pub self_user: Option<UserId>,
    pub name: Arc<str>,
    pub conversations: BTreeMap<ConversationId, Conversation>,
    pub members: HashMap<UserId, Member>,
    pub windows: HashMap<ConversationId, MessageWindow>,
    /// Open threads, keyed by root.
    pub threads: HashMap<MessageId, ThreadWindow>,
    /// Where each thread was read here, since the provider's last thread
    /// mention count, when that read took mentions off the badge: a thread
    /// closed and opened again before the next count starts from it, so
    /// those mentions do not leave twice. Every count clears it, so it holds
    /// at most one entry per mention that count reported.
    pub(crate) thread_reads: HashMap<MessageId, MessageTs>,
    /// The open app form, app shortcuts and the last interaction failure.
    pub interact: crate::interact::InteractBook,
    /// Follow state per thread root, as the user or the provider last set it
    /// (at most `MAX_THREAD_FOLLOW`); see `thread_followed`.
    pub(crate) thread_follow: crate::thread_follow::FollowStates,
    /// Conversations whose newest stored row may not lead up to the newest
    /// messages: a jump stored rows and nothing says how far below they are.
    /// The next message stored on top records the hole ([`crate::jump`]); the
    /// newest page or a catch-up settles it. At most one entry each, holding
    /// the `top_marks` count of the last page that marked it.
    pub(crate) open_tops: HashMap<ConversationId, u64>,
    pub(crate) top_marks: u64,
    /// Catch-up jobs that failed outright, folded into the next plan.
    pub failed_catch_up: crate::sync::FailedJobs,
    /// Channels the last bootstrap did not list and the provider is being
    /// asked about (at most `MAX_GONE_CHECKS`). Any sign the user still has
    /// one (a live message, a membership change, a join) drops it from the
    /// set, and a confirmed removal acts only on ids still in it.
    pub(crate) gone_candidates: HashSet<ConversationId>,
    /// Channels already asked about this session: asked last next time, so a
    /// few kept ones cannot starve the rest.
    pub(crate) gone_asked: HashSet<ConversationId>,
    pub custom_emoji: HashMap<Arc<str>, CustomEmoji>,
    /// The slash commands apps of the workspace answer (empty until loaded).
    pub app_commands: Arc<[crate::app_commands::AppCommand]>,
    /// The workspace's user groups (at most `MAX_USER_GROUPS`), for `@` completion
    /// and group mentions.
    pub user_groups: crate::user_groups::UserGroups,
    /// The provider answered with the groups, so a late store read is ignored.
    pub(crate) user_groups_fresh: bool,
    /// The one group whose members are shown (never more than one, no cache).
    pub user_group_members: Option<crate::user_groups::GroupMembers>,
    pub connection: Connection,
    /// Reconnects so far. A host reads it when it asks for counts or a
    /// catch-up: an answer asked before the last one is applied as
    /// [`Input::OutdatedCounts`](crate::Input::OutdatedCounts) or
    /// [`Input::OutdatedCaughtUp`](crate::Input::OutdatedCaughtUp).
    pub reconnects: u64,
    pub session: Session,
    /// When the session ends (Unix seconds), as the provider last reported it.
    pub session_expires_at: Option<i64>,
    /// Lean mode: no message windows held, counts and notifications only.
    pub lean: bool,
    /// The app reports where a thread is read (`Input::ThreadSeen`): opening
    /// a thread or landing its replies marks nothing read. Off on the desktop.
    pub thread_reads_by_focus: bool,
    /// Conversations asked for by id and not yet answered (a live change to one
    /// the app does not hold), with what the change said (at most
    /// `MAX_CONVERSATION_FETCHES`).
    pub(crate) conversation_fetching: HashMap<ConversationId, crate::model::ConversationMeta>,
    /// Live posts and counts that reached a conversation while it was being
    /// asked for, applied when it arrives (ids bounded by `conversation_fetching`).
    /// Before the first bootstrap, it holds instead the posts and read markers of
    /// conversations (cached ones, and a bounded number of others), which that
    /// bootstrap takes. The newest
    /// `unread::MAX_PENDING_POSTS` posts are kept per id.
    pub(crate) conversation_pending: HashMap<ConversationId, crate::unread::PendingUnread>,
    /// The posts of those that wait to be judged once the first bootstrap has
    /// answered; empty otherwise.
    pub(crate) held_news: crate::unread::HeldNews,
    /// The conversation opened last: what the user is looking at, refetched
    /// after a reconnect so edits, reactions and deletes from the gap land.
    pub opened: Option<ConversationId>,
    /// The main view's conversation and its new-messages marker. Not
    /// `opened`, which a pop-out moves too.
    pub(crate) main_marker: Option<(ConversationId, Option<MessageTs>)>,
    /// The new-messages marker of each pop-out (`popout_marker`): keys are
    /// `unfocused` ones, so bounded by the open pop-outs.
    pub(crate) popout_markers: HashMap<ConversationId, Option<MessageTs>>,
    /// What the panes without the focus show, and the new-messages marker of
    /// each: held until `Input::ShowInPanes` lists others, apart from the
    /// pop-outs. Empty with one pane.
    pub(crate) pane_markers: HashMap<ConversationId, Option<MessageTs>>,
    /// The conversations whose newest page is being refetched (a reconnect,
    /// `Input::Refetch`) and has not landed: rows that page lacks were
    /// deleted. Bounded by the held windows.
    pub(crate) refetching: HashSet<ConversationId>,
    /// Conversations with an older page in flight (`Input::LoadOlder`, until
    /// `OlderLoaded` or `OlderFailed`): one at a time per conversation.
    pub(crate) loading_older: HashSet<ConversationId>,
    /// Conversations whose first page a host is fetching (`begin_history`,
    /// until `HistoryLoaded` or `HistoryFailed`).
    pub(crate) history_pending: HashSet<ConversationId>,
    /// Conversations whose first page failed and was not retried.
    pub(crate) history_failed: HashSet<ConversationId>,
    /// Conversations opened most recently, newest last (at most
    /// `MAX_HELD_WINDOWS`): their message windows are kept, older ones go
    /// (`held::trim`).
    pub(crate) recent: VecDeque<ConversationId>,
    /// Conversations shown beside the main view (pop-outs), held until
    /// `Input::CloseUnfocused`.
    pub(crate) unfocused: HashSet<ConversationId>,
    /// The row the timeline scrolls to and highlights once (a jump).
    pub jump: Option<MessageId>,
    /// The pending date jump: the `FetchAround` target whose answer marks the
    /// first message at or after its ts rather than the exact message.
    pub(crate) date_jump: Option<MessageId>,
    /// From `performance.message_window` (default 200).
    pub window_capacity: usize,
    /// Provider-side scheduled sends, by `post_at`.
    pub scheduled: Vec<ScheduledMessage>,
    /// Schedules Parla keeps and sends itself, by `post_at`.
    pub local_schedules: Vec<LocalSchedule>,
    /// Reminders for self; `None` until loaded.
    pub reminders: Option<Vec<Reminder>>,
    /// Reminders removed optimistically, with the id they followed, for
    /// rollback when the provider refuses the delete.
    pub(crate) reminders_undo: Vec<(Option<ReminderId>, Reminder)>,
    /// The provider's reminder list loader: one read in flight, one pending.
    pub(crate) reminders_sync: crate::reminders_logic::Loader,
    /// Do-not-disturb status per user (self and people on screen).
    pub dnd: HashMap<UserId, DndStatus>,
    /// Per-conversation notification levels and mute flags.
    pub notify_prefs: HashMap<ConversationId, ConversationPrefs>,
    /// Highlight keywords the provider keeps (empty when it keeps none); they
    /// notify in addition to Parla's own keywords.
    pub provider_keywords: Vec<Arc<str>>,
    /// Levels and mute flags kept by Parla when the provider cannot store them
    /// (`caps.notify_prefs` is false); persisted in the store.
    pub local_notify_prefs: HashMap<ConversationId, ConversationPrefs>,
    /// Parla's own per-conversation extras (thread replies, sound, timed
    /// mute); persisted in the store. A default entry is never kept.
    pub local_notify_extras: HashMap<ConversationId, crate::people::NotifyExtras>,
    /// Conversations the user starred. Persisted in the store for an offline
    /// start; a provider that keeps stars (`caps.conversation_stars`) is also
    /// written to and read back, and its set wins.
    pub starred: std::collections::HashSet<ConversationId>,
    /// Conversations whose link previews and images the user collapsed (kept
    /// by Parla only, persisted in the store).
    pub previews_collapsed: std::collections::HashSet<ConversationId>,
    /// Ids set this session: they win over the stored set when it loads later.
    pub previews_collapsed_touched: std::collections::HashSet<ConversationId>,
    /// Ids the user starred or unstarred this session: they win over the
    /// stored set when it loads after them.
    pub starred_touched: std::collections::HashSet<ConversationId>,
    /// The provider's starred set has been read this session: the stored set
    /// no longer overrides memory.
    pub starred_remote_loaded: bool,
    /// Pinned messages per conversation, loaded on demand.
    pub pins: HashMap<ConversationId, Vec<Pin>>,
    /// Bookmarks per conversation, loaded on open.
    pub bookmarks: HashMap<ConversationId, Vec<Bookmark>>,
    /// Saved for later; `None` until loaded.
    pub saved: Option<Page<SavedItem>>,
    /// The Later tab shown; `saved` holds a page of this filter.
    pub saved_filter: crate::saved::SavedFilter,
    /// The activity feed, newest first, at most `ACTIVITY_KEEP` items; `None`
    /// until opened.
    pub activity: Option<Vec<crate::activity::ActivityItem>>,
    /// The aggregate Threads view; `None` until loaded.
    pub thread_inbox: Option<Page<InboxThread>>,
    /// Messages fetched for those lists, at most `MAX_REFERENCED`, oldest
    /// fetched dropped first, cleared in lean mode.
    pub referenced: HashMap<MessageId, Message>,
    /// Loaded profiles, at most `PROFILE_CACHE`, oldest loaded dropped first.
    pub profiles: HashMap<UserId, Profile>,
    /// The profile on screen, if any.
    pub open_profile: Option<UserId>,
    /// Own presence setting; `None` until set or after a failed write.
    pub presence_setting: Option<PresenceSetting>,
    /// The people whose presence is on screen (DM rows, open DM, open
    /// profile), sorted; what the provider was last asked to watch.
    pub presence_watch: BTreeSet<UserId>,
    /// Whether each watched person is active; absent while unknown.
    pub presence: HashMap<UserId, bool>,
    /// Live live call per conversation.
    pub live_calls: HashMap<ConversationId, LiveCall>,
    /// Users currently in any live call.
    pub in_live_call: HashSet<UserId>,
    /// The ring being shown, if any.
    pub ring: Option<Ring>,
    /// From `calls.ring` (`Input::SetRingEnabled`).
    pub ring_enabled: bool,
    /// Unix seconds, from `Input::Clock`.
    pub now_unix: i64,
    /// False after a reconnect until the live call list reloads or 5 s pass.
    pub ring_armed: bool,
    pub(crate) now_mono: Option<Instant>,
    pub(crate) ring_clock: RingClock,
    /// LiveCall list loads in flight and the live updates that overtook them.
    pub(crate) live_call_load: LiveCallLoad,
    /// Who is typing where, and the outbound typing throttle.
    pub(crate) typing: crate::typing::TypingBook,
    /// What the provider supports, so the reducer can gate reads.
    pub caps: Capabilities,
    /// In-flight pin, save and bookmark writes (a failure refetches).
    pub(crate) collections: CollectionsBook,
    /// In-flight optimistic notify writes (a failure refetches).
    pub(crate) notify: NotifyBook,
    /// Load order of `profiles`, oldest first.
    pub(crate) profile_order: VecDeque<UserId>,
    /// People whose profile failed to load with nothing cached, at most
    /// `PROFILE_CACHE`, oldest first.
    pub(crate) profile_failed: VecDeque<UserId>,
    /// Cached profiles a `ProfileChanged` outdated whose reload has not
    /// arrived, at most `PROFILE_CACHE`: the copy shows, the next open reloads.
    pub(crate) profile_stale: VecDeque<UserId>,
    /// Profile loads asked and not yet answered, per person.
    pub(crate) profile_inflight: HashMap<UserId, u32>,
    /// The person whose direct message failed to open from the open profile
    /// (at most one: only the profile on show keeps it).
    pub(crate) open_direct_failed: Option<UserId>,
    /// In-flight optimistic own status and presence writes.
    pub(crate) profile_book: ProfileBook,
    pub(crate) member_book: crate::members_logic::MemberBook,
    pub(crate) sched: SchedBook,
    pub(crate) outbox: Vec<OutboxItem>,
    /// The outbox items whose `CallSend` has not finished yet, in start
    /// order (at most `MAX_IN_FLIGHT`).
    pub(crate) inflight: Vec<ClientMsgId>,
    /// The last sends that left the outbox (settled or discarded), so a store
    /// read that still holds their row cannot bring them back.
    pub(crate) removed: VecDeque<ClientMsgId>,
    /// The last few sends that settled (by echo or answer): a duplicate echo
    /// of one must not be taken for the echo of the send now in flight.
    pub(crate) settled: VecDeque<MessageId>,
    pub(crate) focus: Option<Focus>,
    /// Conversations where "mark unread" suppresses automatic marking.
    pub(crate) unread_hold: HashSet<ConversationId>,
    /// Conversations whose marker this session moved: `false` while the mark
    /// is on its way, `true` once the provider took it. A counts snapshot does
    /// not move their marker (it may predate the mark); a confirmed entry is
    /// dropped by the next snapshot, a failed mark at once.
    pub(crate) read_marks: HashMap<ConversationId, bool>,
    /// Newer-page fetches asked and not answered yet: the `after` of each.
    pub(crate) newer_inflight: HashMap<ConversationId, MessageTs>,
}

impl WorkspaceState {
    /// Set when the newest stored rows of `c` may end short of the newest
    /// messages (`open_tops`). The value changes with every page that says so,
    /// so a host can tell whether its own mark is still the last one.
    pub fn open_top(&self, c: &ConversationId) -> Option<u64> {
        self.open_tops.get(c).copied()
    }

    /// The first history page of `c` failed to load and has not been retried.
    pub fn history_failed(&self, c: &ConversationId) -> bool {
        self.history_failed.contains(c)
    }

    /// An older page of `c` is in flight (load more waits for it).
    pub fn is_loading_older(&self, c: &ConversationId) -> bool {
        self.loading_older.contains(c)
    }

    /// The first page of `c` is being fetched.
    pub fn is_history_pending(&self, c: &ConversationId) -> bool {
        self.history_pending.contains(c)
    }

    /// A host starts fetching the first page of `c`: false when one is
    /// already in flight (do not ask twice); otherwise marks it pending and
    /// clears the failed mark.
    pub fn begin_history(&mut self, c: &ConversationId) -> bool {
        if !self.history_pending.insert(c.clone()) {
            return false;
        }
        self.history_failed.remove(c);
        true
    }

    /// A host starts fetching an older page of `c` the reducer did not ask
    /// for through `Input::LoadOlder` (the reducer asking again, a gap).
    pub fn begin_older(&mut self, c: &ConversationId) {
        self.loading_older.insert(c.clone());
    }

    /// A host is about to run `e`: marks the history fetches it starts
    /// (`begin_history` for a first page, `begin_older` for an older one).
    /// False when `e` is a first page already in flight: do not run it.
    /// Every other effect is `true` and changes nothing.
    pub fn begin_effect(&mut self, e: &crate::Effect) -> bool {
        match e {
            crate::Effect::FetchHistory {
                conversation,
                before: None,
            } => self.begin_history(conversation),
            crate::Effect::FetchHistory {
                conversation,
                before: Some(_),
            }
            | crate::Effect::FetchOlder { conversation, .. } => {
                self.begin_older(conversation);
                true
            }
            _ => true,
        }
    }

    /// The input a failed older-page fetch owes the reducer, so load more may
    /// ask again (`None` for any other effect: a failed first page settles as
    /// `HistoryFailed`, see `effects::Settled`).
    pub fn older_failed_input(e: &crate::Effect) -> Option<crate::Input> {
        match e {
            crate::Effect::FetchHistory {
                conversation,
                before: Some(_),
            } => Some(crate::Input::OlderFailed {
                conversation: conversation.clone(),
            }),
            _ => None,
        }
    }

    /// The held group conversation whose other members are exactly `users`
    /// (any order, the signed-in user not counted), when its members are
    /// listed.
    pub fn group_direct_with(&self, users: &[UserId]) -> Option<&crate::model::Conversation> {
        let mut want: Vec<&UserId> = users
            .iter()
            .filter(|u| self.self_user.as_ref() != Some(u))
            .collect();
        want.sort();
        want.dedup();
        self.conversations.values().find(|c| {
            if c.kind != crate::model::ConversationKind::Group || c.member_ids.is_empty() {
                return false;
            }
            let mut have: Vec<&UserId> = c
                .member_ids
                .iter()
                .filter(|u| self.self_user.as_ref() != Some(u))
                .collect();
            have.sort();
            have.dedup();
            have == want
        })
    }

    /// The instant (Unix seconds) the "session ends soon" warning starts
    /// showing: `SESSION_EXPIRY_LEAD_SECS` before the reported end. `None`
    /// when no end is known or the session already expired.
    pub fn session_warning_at(&self) -> Option<i64> {
        if self.session != Session::Valid {
            return None;
        }
        self.session_expires_at
            .map(|at| at.saturating_sub(SESSION_EXPIRY_LEAD_SECS))
    }

    /// Whether the warning shows at `now` (Unix seconds).
    pub fn session_expiring_soon(&self, now: i64) -> bool {
        self.session_warning_at().is_some_and(|w| now >= w)
    }

    /// Whether a read mark of ours is on record for `c`: `Some(true)` once the
    /// provider confirmed it, `Some(false)` while it is unsettled.
    #[cfg(feature = "test-support")]
    pub fn read_mark(&self, c: &ConversationId) -> Option<bool> {
        self.read_marks.get(c).copied()
    }

    /// The conversation's notification level and mute flag: the provider's
    /// when it keeps them (`caps.notify_prefs`), else Parla's own.
    pub fn prefs_for(&self, c: &ConversationId) -> Option<&ConversationPrefs> {
        if self.caps.notify_prefs {
            self.notify_prefs.get(c)
        } else {
            self.local_notify_prefs.get(c)
        }
    }

    /// The mute flag in force for a conversation: the user's own (the
    /// provider's, or Parla's without `caps.notify_prefs`), else the
    /// conversation's. The one rule for counting mentions and unread.
    pub fn is_muted(&self, c: &crate::model::Conversation) -> bool {
        self.prefs_for(&c.id).map_or(c.is_muted, |p| p.muted)
    }

    /// Takes over the sends `ids`: another session of this workspace called the
    /// provider and its answer will come as `Input::SendFinished`. Call it
    /// before `Input::OutboxLoaded` brings their items, which then stay
    /// `Sending` instead of failing as cut short.
    pub fn adopt_sends(&mut self, ids: impl IntoIterator<Item = ClientMsgId>) {
        for id in ids {
            if !self.inflight.contains(&id) {
                self.inflight.push(id);
            }
        }
    }

    /// Unsent messages in send order.
    /// The client ids of the sends whose calls have not finished yet.
    pub fn outbox_inflight(&self) -> &[ClientMsgId] {
        &self.inflight
    }

    pub fn outbox(&self) -> &[OutboxItem] {
        &self.outbox
    }

    pub fn new(workspace: WorkspaceKey, window_capacity: usize) -> Self {
        Self {
            workspace,
            self_user: None,
            name: Arc::from(""),
            conversations: BTreeMap::new(),
            members: HashMap::new(),
            windows: HashMap::new(),
            threads: HashMap::new(),
            thread_reads: HashMap::new(),
            interact: Default::default(),
            thread_follow: Default::default(),
            open_tops: HashMap::new(),
            top_marks: 0,
            failed_catch_up: Default::default(),
            gone_candidates: HashSet::new(),
            gone_asked: HashSet::new(),
            custom_emoji: HashMap::new(),
            app_commands: Arc::from(Vec::new()),
            user_groups: HashMap::new(),
            user_groups_fresh: false,
            user_group_members: None,
            connection: Connection::Connecting,
            reconnects: 0,
            session: Session::Valid,
            session_expires_at: None,
            lean: false,
            thread_reads_by_focus: false,
            opened: None,
            main_marker: None,
            popout_markers: HashMap::new(),
            pane_markers: HashMap::new(),
            refetching: HashSet::new(),
            loading_older: HashSet::new(),
            history_pending: HashSet::new(),
            history_failed: HashSet::new(),
            recent: VecDeque::new(),
            unfocused: HashSet::new(),
            jump: None,
            date_jump: None,
            conversation_fetching: HashMap::new(),
            conversation_pending: HashMap::new(),
            held_news: Default::default(),
            window_capacity,
            scheduled: Vec::new(),
            local_schedules: Vec::new(),
            reminders: None,
            reminders_undo: Vec::new(),
            reminders_sync: Default::default(),
            dnd: HashMap::new(),
            notify_prefs: HashMap::new(),
            provider_keywords: Vec::new(),
            local_notify_prefs: HashMap::new(),
            local_notify_extras: HashMap::new(),
            starred: std::collections::HashSet::new(),
            previews_collapsed: std::collections::HashSet::new(),
            previews_collapsed_touched: std::collections::HashSet::new(),
            starred_touched: std::collections::HashSet::new(),
            starred_remote_loaded: false,
            pins: HashMap::new(),
            bookmarks: HashMap::new(),
            saved: None,
            saved_filter: crate::saved::SavedFilter::default(),
            activity: None,
            thread_inbox: None,
            referenced: HashMap::new(),
            profiles: HashMap::new(),
            open_profile: None,
            presence_setting: None,
            presence_watch: BTreeSet::new(),
            presence: HashMap::new(),
            live_calls: HashMap::new(),
            in_live_call: HashSet::new(),
            ring: None,
            ring_enabled: true,
            now_unix: 0,
            ring_armed: true,
            now_mono: None,
            ring_clock: RingClock {
                arm_at: None,
                dismissed: Vec::new(),
            },
            live_call_load: LiveCallLoad::default(),
            typing: Default::default(),
            caps: Capabilities::default(),
            collections: CollectionsBook::default(),
            notify: NotifyBook::default(),
            profile_order: VecDeque::new(),
            profile_failed: VecDeque::new(),
            profile_stale: VecDeque::new(),
            profile_inflight: HashMap::new(),
            open_direct_failed: None,
            profile_book: ProfileBook::default(),
            member_book: Default::default(),
            sched: SchedBook::default(),
            outbox: Vec::new(),
            inflight: Vec::new(),
            removed: VecDeque::new(),
            settled: VecDeque::new(),
            focus: None,
            unread_hold: HashSet::new(),
            read_marks: HashMap::new(),
            newer_inflight: HashMap::new(),
        }
    }
}
