use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use settings::{ProviderId, WorkspaceKey};
use url::Url;

use crate::accounts::AccountInfo;
use crate::activity::ActivityItem;
use crate::app_commands::{AppCommand, AppCommandError};
use crate::call_surface::{CallMedia, CallMediaAnswer, CallSurface, NativeCallJoin, RelayCallJoin};
use crate::canvas::Canvas;
use crate::caps::Capabilities;
use crate::compose::{ContentEncoder, PlainEncoder};
use crate::content::{ContentParser, ExtCodec};
use crate::files::Upload;
use crate::ids::{ClientMsgId, ConversationId, FileId, MessageId, MessageTs, RemoteUrl, UserId};
use crate::live_call::{LiveCall, LiveCallId};
use crate::model::{
    Bootstrap, Conversation, HistoryPage, Member, Message, ProviderError, ProviderEvent,
};
use crate::people::{ConversationPrefs, DndStatus, PresenceSetting, Profile, Status};
use crate::reactions::CustomEmoji;
use crate::reminder::{Reminder, ReminderId};
use crate::rich::EmojiRef;
use crate::saved::{Bookmark, BookmarkId, InboxThread, Pin, SavedChange, SavedFilter, SavedItem};
use crate::schedule::ScheduledMessage;
use crate::search::{AroundPage, FileHit, FileListQuery, MessageHit, Page, SearchQuery};
use crate::sync_types::ConversationCounts;

/// A provider permalink resolved to a neutral conversation target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPermalink {
    /// Provider-defined hint used to match the signed-in workspace: the
    /// workspace's web host or origin, or the workspace id itself (a link in
    /// the provider's own URL scheme names the workspace by id).
    pub workspace_hint: Arc<str>,
    pub conversation: ConversationId,
    pub ts: Option<MessageTs>,
    pub thread: Option<MessageTs>,
}

/// Minimal on purpose; reshaped when a second provider arrives.
pub trait ChatProvider: Send + Sync + 'static {
    fn workspace(&self) -> &WorkspaceKey;
    fn capabilities(&self) -> &Capabilities;
    fn bootstrap(&self) -> BoxFuture<'_, Result<Bootstrap, ProviderError>>;
    fn history(
        &self,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>>;
    fn send(
        &self,
        c: &ConversationId,
        text: &str,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>>;
    fn edit(&self, id: &MessageId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>>;
    fn delete(&self, id: &MessageId) -> BoxFuture<'_, Result<(), ProviderError>>;
    fn mark_read(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>>;
    fn events(&self) -> BoxStream<'static, ProviderEvent>;

    /// Newest first, strictly between `after` and `before`; paging continues
    /// with `before` = the oldest ts received.
    fn history_between(
        &self,
        c: &ConversationId,
        after: MessageTs,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>>;
    /// Ascending, root first when `after` is `None`.
    fn replies(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>>;
    fn reply(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        text: &str,
        broadcast: bool,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>>;
    fn react(
        &self,
        id: &MessageId,
        emoji: &EmojiRef,
        add: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>>;
    fn mark_thread_read(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>>;
    fn counts(&self) -> BoxFuture<'_, Result<Vec<ConversationCounts>, ProviderError>>;
    fn custom_emoji(&self) -> BoxFuture<'_, Result<Vec<CustomEmoji>, ProviderError>>;
    fn fetch(
        &self,
        url: &RemoteUrl,
        max_bytes: u64,
    ) -> BoxFuture<'_, Result<Vec<u8>, ProviderError>>;
    fn download(&self, url: &RemoteUrl, dest: &Path) -> BoxFuture<'_, Result<u64, ProviderError>>;
    fn upload(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: Vec<Upload>,
        text: Option<&str>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>>;
    /// Permalink to open in a browser, when the provider has one.
    fn web_url(&self, id: &MessageId) -> Option<String>;
    /// Link to conversation `c` in the provider's own client, when it has
    /// one (the row menu's Copy link).
    fn conversation_web_url(&self, _c: &ConversationId) -> Option<String> {
        None
    }
    /// The workspace's web origin or base URL, when the provider knows one.
    /// Used to match inbound permalinks to a signed-in workspace.
    fn web_origin(&self) -> Option<String> {
        None
    }

    /// Skips the wait before the next automatic reconnect attempt. A no-op
    /// when connected, or for a provider that has no connection to retry.
    fn reconnect_now(&self) {}

    /// Drops the realtime connection while the app is in the background and
    /// keeps the session's data; `reconnect_now` brings it back. A no-op for a
    /// provider that has no connection to drop (the default).
    fn suspend(&self) {}

    /// Tells the others in `conversation` (its thread `thread` when set) that
    /// the user is typing. Fire and forget, already throttled by the caller;
    /// needs `Capabilities::typing`, a no-op otherwise.
    fn typing(&self, _conversation: &ConversationId, _thread: Option<&MessageTs>) {}

    // ---- M3. Every method below defaults to `Unsupported`; a provider opts
    // in by implementing it and setting the matching `Capabilities` flag.

    fn search_messages(
        &self,
        _q: &SearchQuery,
        _cursor: Option<Arc<str>>,
        _limit: u32,
    ) -> BoxFuture<'_, Result<Page<MessageHit>, ProviderError>> {
        unsupported()
    }
    fn search_files(
        &self,
        _q: &SearchQuery,
        _cursor: Option<Arc<str>>,
        _limit: u32,
    ) -> BoxFuture<'_, Result<Page<FileHit>, ProviderError>> {
        unsupported()
    }
    /// Every file shared in the workspace the user can see, newest first,
    /// filtered by type and uploader (the Files page). Needs
    /// `Capabilities::list_files`.
    fn list_files(
        &self,
        _q: &FileListQuery,
        _cursor: Option<Arc<str>>,
        _limit: u32,
    ) -> BoxFuture<'_, Result<Page<FileHit>, ProviderError>> {
        unsupported()
    }
    fn search_people(
        &self,
        _text: &str,
        _limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        unsupported()
    }
    fn search_conversations(
        &self,
        _text: &str,
        _limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, ProviderError>> {
        unsupported()
    }
    /// Messages around `ts` (ascending, `ts` included): `limit / 2` up to and
    /// including `ts`, then `limit / 2` after it.
    ///
    /// `history_between` answers newest first, so the messages right after
    /// `ts` are reached by paging down from an upper bound: an hour, a day,
    /// a week, a month and a year after `ts`, then none. The first bound
    /// whose range holds more than `limit / 2` messages is paged through, at most
    /// [`AROUND_MAX_PAGES`] pages, and fails when that is not enough. A
    /// provider with an oldest-anchored read overrides this.
    fn history_around(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
        limit: u32,
    ) -> BoxFuture<'_, Result<AroundPage, ProviderError>> {
        let (c, ts) = (c.clone(), ts.clone());
        Box::pin(async move {
            let half = (limit / 2).max(1);
            let upto = self.history(&c, Some(ts.just_after()), half).await?;
            let secs = ts.0.split('.').next().and_then(|s| s.parse::<u64>().ok());
            let mut bounds: Vec<Option<MessageTs>> = match secs {
                Some(s) => [3_600u64, 86_400, 7 * 86_400, 30 * 86_400, 365 * 86_400]
                    .into_iter()
                    .map(|d| {
                        Some(MessageTs(Arc::from(format!(
                            "{}.000000",
                            s.saturating_add(d)
                        ))))
                    })
                    .collect(),
                None => Vec::new(),
            };
            bounds.push(None);
            let mut after: Vec<Message> = Vec::new();
            let mut has_more_after = false;
            for bound in bounds {
                after.clear();
                let mut before = bound.clone();
                let mut pages = 0;
                loop {
                    let page = self
                        .history_between(&c, ts.clone(), before.clone(), half)
                        .await?;
                    before = page.messages.iter().map(|m| m.id.ts.clone()).min();
                    let more = page.has_more && before.is_some();
                    after.extend(page.messages);
                    if !more {
                        break;
                    }
                    pages += 1;
                    if pages >= AROUND_MAX_PAGES {
                        return Err(ProviderError::Other(
                            "message is too far from the newest one".into(),
                        ));
                    }
                }
                // One more than `half` proves there is more after the page.
                if after.len() > half as usize || bound.is_none() {
                    has_more_after = after.len() > half as usize;
                    break;
                }
            }
            after.sort_by(|a, b| a.id.ts.cmp(&b.id.ts));
            after.truncate(half as usize);
            let mut messages = upto.messages;
            messages.extend(after);
            Ok(AroundPage {
                messages,
                has_more_before: upto.has_more,
                has_more_after,
            })
        })
    }
    fn schedule(
        &self,
        _c: &ConversationId,
        _thread: Option<MessageTs>,
        _text: &str,
        _post_at: i64,
    ) -> BoxFuture<'_, Result<ScheduledMessage, ProviderError>> {
        unsupported()
    }
    fn scheduled(&self) -> BoxFuture<'_, Result<Vec<ScheduledMessage>, ProviderError>> {
        unsupported()
    }
    fn delete_scheduled(&self, _s: &ScheduledMessage) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn reminders(&self) -> BoxFuture<'_, Result<Vec<Reminder>, ProviderError>> {
        unsupported()
    }
    fn add_reminder(
        &self,
        _text: &str,
        _when: &str,
        _due: Option<&crate::Due>,
        _user: Option<&UserId>,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        unsupported()
    }
    /// Moves one of the provider's reminders to `until` (unix seconds); it is
    /// open again. Needs `Capabilities::reminder_snooze`.
    fn snooze_reminder(
        &self,
        _id: &ReminderId,
        _until: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Reminds the user about a message at `due` (unix seconds). Needs
    /// `Capabilities::message_reminders`.
    fn remind_message(
        &self,
        _id: &MessageId,
        _due: i64,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        unsupported()
    }
    fn complete_reminder(&self, _id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn delete_reminder(&self, _id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn profile(&self, _u: &UserId) -> BoxFuture<'_, Result<Profile, ProviderError>> {
        unsupported()
    }
    fn set_status(&self, _s: Option<Status>) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The editable custom profile fields of the workspace, in display order.
    /// Needs `Capabilities::profile_edit`.
    fn profile_fields(
        &self,
    ) -> BoxFuture<'_, Result<Vec<crate::people::ProfileFieldDef>, ProviderError>> {
        unsupported()
    }
    /// Saves the changed parts of the own profile. Needs `Capabilities::profile_edit`.
    fn set_profile(
        &self,
        _e: crate::people::ProfileEdit,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Sets the own photo from a local image file; the provider reads, crops
    /// and uploads it. Needs `Capabilities::profile_photo`.
    fn set_photo(&self, _path: std::path::PathBuf) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Removes the own photo. Needs `Capabilities::profile_photo`.
    fn remove_photo(&self) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn set_presence(&self, _p: PresenceSetting) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Replaces the set of people whose presence changes are pushed (those on
    /// screen). Needs `Capabilities::presence_watch`.
    fn watch_presence(&self, _users: &[UserId]) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The person is using the app (a key press or mouse move, or the window
    /// came to the front). Providers that report presence turn it into one
    /// cheap, rate-limited signal; the default does nothing. Called often, so
    /// it must not block or allocate.
    fn user_active(&self) {}
    /// Opens (or creates) the one-to-one direct message with `user` and returns
    /// it. Needs `Capabilities::open_direct`.
    fn open_direct(&self, _user: &UserId) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        unsupported()
    }
    /// Opens (or creates) the group conversation with `users`, the other
    /// people (the signed-in user excluded, two or more), and returns it. The
    /// existing group answers when there is one. Needs
    /// `Capabilities::group_direct`.
    fn open_group(&self, _users: &[UserId]) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        unsupported()
    }
    /// Hides a direct or group conversation from the list (it comes back
    /// with a new message). Needs `Capabilities::close_direct`.
    fn close_conversation(&self, _c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The signed-in user's own do-not-disturb state.
    fn dnd(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        unsupported()
    }
    fn dnd_users(
        &self,
        _users: &[UserId],
    ) -> BoxFuture<'_, Result<HashMap<UserId, DndStatus>, ProviderError>> {
        unsupported()
    }
    fn snooze(&self, _minutes: u32) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        unsupported()
    }
    fn end_snooze(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        unsupported()
    }
    fn notify_prefs(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, ConversationPrefs>, ProviderError>> {
        unsupported()
    }
    fn set_notify_prefs(
        &self,
        _c: &ConversationId,
        _p: ConversationPrefs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn live_calls(&self) -> BoxFuture<'_, Result<Vec<LiveCall>, ProviderError>> {
        unsupported()
    }
    fn decline_live_call(
        &self,
        _c: &ConversationId,
        _id: &LiveCallId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Rings these people into the call (`Capabilities::live_call_invite`). One failed
    /// person does not stop the rest: the report says who was rung and who not, and why.
    fn invite_to_live_call(
        &self,
        _c: &ConversationId,
        _id: &LiveCallId,
        _users: &[UserId],
    ) -> BoxFuture<'_, Result<crate::InviteReport, ProviderError>> {
        unsupported()
    }
    /// One message by id.
    fn message(&self, _id: &MessageId) -> BoxFuture<'_, Result<Message, ProviderError>> {
        unsupported()
    }
    /// One conversation by id (`Capabilities::conversation_lookup`), for a live
    /// change to one the app does not hold yet.
    fn conversation(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        unsupported()
    }
    /// Whether the signed-in user no longer has this channel: it was deleted
    /// or the user is not in it any more (`Capabilities::conversation_lookup`).
    /// Only a definite answer is `Ok(true)`; anything uncertain is `Ok(false)`
    /// or an error, and the cached channel is kept.
    fn conversation_gone(&self, _c: &Conversation) -> BoxFuture<'_, Result<bool, ProviderError>> {
        unsupported()
    }
    fn pins(&self, _c: &ConversationId) -> BoxFuture<'_, Result<Vec<Pin>, ProviderError>> {
        unsupported()
    }
    fn set_pinned(
        &self,
        _id: &MessageId,
        _pinned: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn bookmarks(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<Bookmark>, ProviderError>> {
        unsupported()
    }
    fn add_bookmark(
        &self,
        _c: &ConversationId,
        _title: &str,
        _link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        unsupported()
    }
    fn edit_bookmark(
        &self,
        _c: &ConversationId,
        _id: &BookmarkId,
        _title: &str,
        _link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        unsupported()
    }
    fn remove_bookmark(
        &self,
        _c: &ConversationId,
        _id: &BookmarkId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn saved(
        &self,
        _filter: SavedFilter,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<SavedItem>, ProviderError>> {
        unsupported()
    }
    /// Mark a saved item done or not, archive it or give it a due date
    /// (`Capabilities::saved_manage`).
    fn update_saved(
        &self,
        _id: &MessageId,
        _change: SavedChange,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn set_saved(&self, _id: &MessageId, _saved: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The activity feed, newest first (`Capabilities::activity`).
    fn activity(
        &self,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<ActivityItem>, ProviderError>> {
        unsupported()
    }
    /// Mark that one feed item read in the provider (`Capabilities::activity`).
    fn mark_activity_read(&self, _item: &ActivityItem) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn thread_inbox(
        &self,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<InboxThread>, ProviderError>> {
        unsupported()
    }
    /// Follows (`follow`) or unfollows the thread under `root`: whether its
    /// replies reach the user. `last_read` is the user's read cursor in the thread when
    /// known. Needs `Capabilities::thread_follow`.
    fn set_thread_followed(
        &self,
        _root: &MessageId,
        _follow: bool,
        _last_read: Option<&MessageTs>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Members by id, for authors the bootstrap directory did not carry.
    /// Ids the provider does not know are left out of the answer.
    fn members(&self, _ids: &[UserId]) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        unsupported()
    }
    /// The workspace's user groups (`Capabilities::user_groups`), for `@`
    /// completion and mentions of groups.
    fn user_groups(
        &self,
    ) -> BoxFuture<'_, Result<Vec<crate::user_groups::UserGroup>, ProviderError>> {
        unsupported()
    }
    /// Reads the list document `file`: its columns and at most `MAX_LIST_ROWS` rows.
    /// Needs `Capabilities::lists`.
    fn list(
        &self,
        _file: &FileId,
    ) -> BoxFuture<'_, Result<crate::list_doc::ListDoc, ProviderError>> {
        unsupported()
    }
    /// The members of user group `id` (`Capabilities::user_groups`).
    fn user_group_members(&self, _id: &str) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        unsupported()
    }
    /// Sends `text` (encoded as a message) as a me-message in `c`. No row is
    /// answered: it arrives as a live event (`Capabilities::me_messages`).
    fn send_me(
        &self,
        _c: &ConversationId,
        _text: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// An app's control in message `msg` was pressed or changed
    /// (`Capabilities::interactive_controls`). The app's reaction arrives as
    /// live events.
    fn press_control(
        &self,
        _msg: &MessageId,
        _control: &crate::ControlRef,
        _input: &crate::ControlInput,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Submits the values of the form `form` an app opened.
    fn submit_form(
        &self,
        _form: &crate::FormId,
        _values: &[crate::FormValue],
    ) -> BoxFuture<'_, Result<crate::FormOutcome, ProviderError>> {
        unsupported()
    }
    /// The shortcuts the user's apps offer (`Capabilities::app_shortcuts`).
    fn app_shortcuts(&self) -> BoxFuture<'_, Result<Vec<crate::AppShortcut>, ProviderError>> {
        unsupported()
    }
    /// Runs `shortcut` in `conversation`, on `message` for a message shortcut.
    fn run_shortcut(
        &self,
        _shortcut: &crate::AppShortcut,
        _conversation: &ConversationId,
        _message: Option<&MessageId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Deletes the file `file` the user uploaded, wherever it is shared. The
    /// answer is only success or failure: the host marks the file deleted
    /// itself (`Capabilities::delete_files`).
    fn delete_file(&self, _file: &FileId) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Forwards message `m` to conversation `to` with an optional `note`
    /// (already trimmed, maybe empty). `note` is wire markup, encoded by the
    /// caller like the text of `send_me`. No row is answered: it arrives as a
    /// live event (`Capabilities::forward`).
    fn forward(
        &self,
        _m: &MessageId,
        _to: &ConversationId,
        _note: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The slash commands apps of the workspace answer
    /// (`Capabilities::app_commands`).
    fn app_commands(&self) -> BoxFuture<'_, Result<Vec<AppCommand>, ProviderError>> {
        unsupported()
    }
    /// Runs app command `cmd` with the text after it in `c` (in the thread
    /// under `thread` when given). The app's answer arrives as a live event.
    /// Never retried: a second run would repeat the app's side effects.
    fn run_app_command(
        &self,
        _c: &ConversationId,
        _thread: Option<&MessageTs>,
        _cmd: &AppCommand,
        _text: &str,
    ) -> BoxFuture<'_, Result<(), AppCommandError>> {
        Box::pin(std::future::ready(Err(AppCommandError::Provider(
            ProviderError::Unsupported,
        ))))
    }
    // ---- Channel admin (`Capabilities::channel_admin`).

    /// Creates a channel named `name` (already normalized); `private` makes it
    /// invite-only. Answers the new conversation, the user a member.
    fn create_channel(
        &self,
        _name: &str,
        _private: bool,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        unsupported()
    }
    /// Channels the user can see, members or not, matching `query` (all when
    /// blank), a page at a time; `purpose` and `member_count` filled when known.
    /// `archived` asks for only the archived channels; false lists only the
    /// active ones.
    fn browse_channels(
        &self,
        _query: &str,
        _cursor: Option<Arc<str>>,
        _limit: u32,
        _archived: bool,
    ) -> BoxFuture<'_, Result<Page<Conversation>, ProviderError>> {
        unsupported()
    }
    /// Joins a channel; answers it with the user a member.
    fn join_conversation(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        unsupported()
    }
    fn leave_conversation(&self, _c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn archive_conversation(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Brings an archived channel back.
    fn unarchive_conversation(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn rename_conversation(
        &self,
        _c: &ConversationId,
        _name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn set_topic(
        &self,
        _c: &ConversationId,
        _topic: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Sets the description (what the channel is for).
    fn set_purpose(
        &self,
        _c: &ConversationId,
        _purpose: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Invites people; the answer says who was added and why the others
    /// were not.
    fn invite(
        &self,
        _c: &ConversationId,
        _users: &[UserId],
    ) -> BoxFuture<'_, Result<crate::InviteReport, ProviderError>> {
        unsupported()
    }
    /// Removes one person from a channel.
    fn remove_member(
        &self,
        _c: &ConversationId,
        _user: &UserId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Everyone in a channel (all pages), for the invite picker.
    fn conversation_members(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        unsupported()
    }
    /// The name `typed` as the provider would store it and what is wrong with
    /// it. The default only trims and refuses a blank name.
    fn check_channel_name(&self, typed: &str) -> crate::ChannelName {
        let name = typed.trim().to_string();
        crate::ChannelName {
            problem: name.is_empty().then_some(crate::NameProblem::Empty),
            name,
        }
    }
    /// Stars or unstars a conversation on the provider
    /// (`Capabilities::conversation_stars`).
    fn set_conversation_starred(
        &self,
        _c: &ConversationId,
        _starred: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// The conversations the user has starred on the provider
    /// (`Capabilities::conversation_stars`); the whole set, read at start-up
    /// and after a reconnect.
    fn starred_conversations(&self) -> BoxFuture<'_, Result<Vec<ConversationId>, ProviderError>> {
        unsupported()
    }
    /// The user's own sections on the provider, in display order
    /// (`Capabilities::sidebar_sections`).
    fn sidebar_sections(&self) -> BoxFuture<'_, Result<Vec<crate::RemoteSection>, ProviderError>> {
        unsupported()
    }
    /// The drafts the user has on the provider (`Capabilities::drafts_sync`).
    fn drafts(&self) -> BoxFuture<'_, Result<Vec<crate::RemoteDraft>, ProviderError>> {
        unsupported()
    }
    /// Stores the draft for `key` on the provider, `text` in the form
    /// `send_message` takes; `None` deletes it. `edited` is the Unix seconds
    /// of the local edit.
    fn put_draft(
        &self,
        _key: &crate::DraftKey,
        _text: Option<&str>,
        _edited: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Creates a section above the custom section `before` (last for `None`);
    /// answers its id.
    fn create_section(
        &self,
        _name: &str,
        _before: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<crate::RemoteSectionId, ProviderError>> {
        unsupported()
    }
    fn rename_section(
        &self,
        _id: &crate::RemoteSectionId,
        _name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Moves a section above the custom section `before` (last for `None`).
    fn move_section(
        &self,
        _id: &crate::RemoteSectionId,
        _before: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    fn delete_section(
        &self,
        _id: &crate::RemoteSectionId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Takes a conversation out of the section `from` and puts it in `to`
    /// (`None` is its own section, Channels or Direct messages).
    fn move_section_conversation(
        &self,
        _c: &ConversationId,
        _from: Option<&crate::RemoteSectionId>,
        _to: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Where the provider's live call for `c` can be joined in a browser.
    fn live_call_url(&self, _c: &ConversationId) -> Option<String> {
        None
    }
    /// The workspace user a live call's attendee stands for, from the
    /// external user id the call service reports for it. The default takes
    /// the id as the user id; a provider whose call ids are composite
    /// overrides it.
    fn call_attendee_user(&self, external_user_id: &str) -> Option<crate::ids::UserId> {
        (!external_user_id.is_empty()).then(|| crate::ids::UserId(external_user_id.into()))
    }
    /// A URL that hands the conversation to the provider's own app.
    fn app_url(&self, _c: &ConversationId) -> Option<String> {
        None
    }
    /// What the call window needs to open the live call for `c`.
    fn call_surface(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<CallSurface, ProviderError>> {
        unsupported()
    }
    /// What a native client needs to join the call for `c` (default: unsupported).
    fn native_call_join(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        unsupported()
    }
    /// Starts a new call in `c` and returns what a native client needs to join
    /// it (default: the same as `native_call_join`).
    fn native_call_start(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        self.native_call_join(c)
    }
    /// What a native client needs to join the call for `c` through a media
    /// relay; starts the call when none runs. Each answer carries fresh
    /// tickets, so a reconnect calls it again (default: unsupported).
    fn relay_call_join(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<RelayCallJoin, ProviderError>> {
        unsupported()
    }
    /// Turns this person's camera or screen on or off in the relay call
    /// `call` of `c` (the `call_id` of its [`RelayCallJoin`]). Turning one
    /// on is asked before any video is sent: the call takes a limited
    /// number, and `Full` says it has them (default: unsupported).
    fn set_call_media(
        &self,
        _c: &ConversationId,
        _call: &str,
        _media: CallMedia,
        _on: bool,
    ) -> BoxFuture<'_, Result<CallMediaAnswer, ProviderError>> {
        unsupported()
    }
    /// Starts a webinar in `c` (`Capabilities::call_webinars`): the starter
    /// joins as its host, through the relay, as
    /// [`relay_call_join`](ChatProvider::relay_call_join) (default:
    /// unsupported).
    fn start_webinar(
        &self,
        _c: &ConversationId,
        _w: &crate::WebinarStart,
    ) -> BoxFuture<'_, Result<RelayCallJoin, ProviderError>> {
        unsupported()
    }
    /// Sets `user`'s role in the webinar `call` of `c` (`user` is a user id
    /// or `guest:<id>`). A host sets any; a panelist only their own to
    /// attendee (default: unsupported).
    fn set_call_role(
        &self,
        _c: &ConversationId,
        _call: &str,
        _user: &str,
        _role: crate::CallRole,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// One page of the webinar's attendees, from `cursor` (hosts and
    /// panelists; default: unsupported).
    fn call_attendees(
        &self,
        _c: &ConversationId,
        _call: &str,
        _cursor: Option<&str>,
    ) -> BoxFuture<'_, Result<crate::CallAttendeePage, ProviderError>> {
        unsupported()
    }
    /// Raises or lowers this person's hand in `call` (default: unsupported).
    fn set_call_hand(
        &self,
        _c: &ConversationId,
        _call: &str,
        _up: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Sends a short-lived reaction in `call` (in a webinar an attendee's
    /// is summed with the audience's; default: unsupported).
    fn send_call_reaction(
        &self,
        _c: &ConversationId,
        _call: &str,
        _emoji: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Asks a question in the webinar `call` (default: unsupported).
    fn post_call_question(
        &self,
        _c: &ConversationId,
        _call: &str,
        _text: &str,
        _anonymous: bool,
    ) -> BoxFuture<'_, Result<crate::CallQuestion, ProviderError>> {
        unsupported()
    }
    /// The webinar's questions as this person may see them, sorted
    /// (default: unsupported).
    fn call_questions(
        &self,
        _c: &ConversationId,
        _call: &str,
    ) -> BoxFuture<'_, Result<Vec<crate::CallQuestion>, ProviderError>> {
        unsupported()
    }
    /// Votes for a question (`on`) or takes the vote back (default:
    /// unsupported).
    fn vote_call_question(
        &self,
        _c: &ConversationId,
        _call: &str,
        _question: &str,
        _on: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Marks a question answered or dismissed, or opens it again (hosts and
    /// panelists; default: unsupported).
    fn set_call_question_state(
        &self,
        _c: &ConversationId,
        _call: &str,
        _question: &str,
        _state: crate::CallQuestionState,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Deletes a question (its author while open, or a host; default:
    /// unsupported).
    fn delete_call_question(
        &self,
        _c: &ConversationId,
        _call: &str,
        _question: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Removes `user` (a user id or `guest:<id>`) from the call (hosts of a
    /// webinar; default: unsupported).
    fn remove_call_participant(
        &self,
        _c: &ConversationId,
        _call: &str,
        _user: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// A new guest link of the call (a webinar's hosts): its address
    /// (default: unsupported).
    fn call_guest_link(
        &self,
        _c: &ConversationId,
        _call: &str,
    ) -> BoxFuture<'_, Result<String, ProviderError>> {
        unsupported()
    }
    /// Reads the canvas document `file` (its title, body and web link).
    /// Needs `Capabilities::canvases`.
    fn canvas(&self, _file: &FileId) -> BoxFuture<'_, Result<Canvas, ProviderError>> {
        unsupported()
    }
    /// The file id of the canvas pinned to conversation `c`, `None` when it
    /// has none. Needs `Capabilities::canvases`.
    fn conversation_canvas(
        &self,
        _c: &ConversationId,
    ) -> BoxFuture<'_, Result<Option<FileId>, ProviderError>> {
        unsupported()
    }
    /// Tells the provider we left the live call for `c` (default: nothing to do).
    fn leave_live_call(&self, _c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Most pages `history_around`'s default reads past the target.
pub const AROUND_MAX_PAGES: u32 = 8;

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, ProviderError>> {
    Box::pin(std::future::ready(Err(ProviderError::Unsupported)))
}

/// What the registry holds, one per provider.
pub trait ProviderFactory: Send + Sync {
    fn id(&self) -> &ProviderId;
    fn display_name(&self) -> &str;
    fn accounts(&self) -> Vec<WorkspaceKey>;
    fn start(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Arc<dyn ChatProvider>, ProviderError>>;
    fn ext_codec(&self) -> Arc<dyn ExtCodec>;
    fn content_parser(&self) -> Arc<dyn ContentParser>;
    /// The provider's message catalog (error texts, the unofficial notice
    /// under the id `unofficial-notice`); the shell registers it with the
    /// localizer.
    fn catalog(&self) -> &'static i18n::Catalog;
    /// One entry per account, for the workspace rail and the account list
    /// (default: the account id as the name).
    fn account_info(&self) -> Vec<AccountInfo> {
        self.accounts()
            .into_iter()
            .map(|key| AccountInfo {
                name: Arc::from(key.id.0.as_str()),
                key,
                org: None,
                icon: None,
            })
            .collect()
    }
    /// Deletes the stored sign-in of `ws` and nothing else: the first step of a
    /// removal. An error means it is still stored, so the caller keeps the
    /// workspace. A sign-in that is not there counts as deleted. A provider
    /// without a separate step does it all in [`Self::remove`].
    fn delete_sign_in(&self, _ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    /// Deletes the provider's secrets, then the account row, for `ws`. The row
    /// stays when the secrets could not be deleted.
    fn remove(&self, _ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        unsupported()
    }
    /// Encodes composed text into the provider's wire markup.
    fn encoder(&self) -> Arc<dyn ContentEncoder> {
        Arc::new(PlainEncoder)
    }
    /// Parses an https provider permalink into a neutral target. `None` when
    /// this provider does not own the URL.
    fn parse_permalink(&self, _url: &Url) -> Option<ParsedPermalink> {
        None
    }
    /// URL schemes the provider documents for links into its own app (not
    /// `http`/`https`), which [`parse_permalink`](Self::parse_permalink)
    /// understands. The shell can ask the OS to send them to Parla.
    fn link_schemes(&self) -> &'static [&'static str] {
        &[]
    }
    /// Whether the stored credential of `ws` is present (a locked or
    /// unreadable store counts as present: it does not mean the account
    /// expired). Default: every account has its credential.
    fn has_credential(&self, _ws: &WorkspaceKey) -> bool {
        true
    }
    /// The web origin (scheme and host, no trailing slash) of the saved
    /// account `ws`, known without starting it, for matching a permalink's
    /// host to a workspace that is not running. Reads the saved account, so
    /// call it off the main thread. Default: unknown.
    fn account_web_origin(&self, _ws: &WorkspaceKey) -> Option<String> {
        None
    }
}
