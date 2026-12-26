use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use domain::{
    Capabilities, ClientMsgId, ContentParser, Conversation, ConversationId, CustomEmoji,
    DeliveryState, EmojiRef, FileId, FileRef, ImageRef, Member, Message, MessageId, MessageTs,
    MessageWindow, PlainParser, RemoteUrl, UserId,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ListAlignment, ListState, Pixels, Render, ScrollHandle, SharedString, Window, actions, div,
    list, prelude::*, px,
};
use i18n::Translate as _;
use jiff::tz::TimeZone;
use settings::{Clock, InlineImages};
use themes::ActiveTheme;
use themes::parla_tokens;

use crate::attachment_strip as strip;
use crate::broadcast_context::BroadcastCache;
use crate::clip::{self, ClipAction, ClipControl, ClipController, ClipKey, ClipState};
use crate::emoji_picker::{EmojiPicked, EmojiPicker, PickerDismissed};
use crate::files::{self, FileNotice};
use crate::icon::IconName;
use crate::message_actions::{MessageAction, actions_for};
use crate::message_row::{AuthorLink, MessageRow, author_name, format_time};
use crate::plugin_view::ViewUi;
use crate::reaction_motion::ReactionMotion;
use crate::reactions::{Pill, pills_row};
use crate::render_cache::RenderCache;
use crate::rich_text::{
    OpenConversation, OpenUrl, OpenUser, RichColors, RichTextCx, render_rich_text,
};
use crate::snippet;
use crate::thread_summary::{SummaryCache, ThreadSummary, authors_of, summary_for};
use crate::timeline_dividers::{self, Lead, RowLayout, TopEdge};
use crate::timeline_motion::{Offset, RowPart, Rows, Run};
use crate::vtt as clip_vtt;

actions!(
    timeline,
    [
        EditMessage,
        DeleteMessage,
        AddReaction,
        OpenThread,
        MarkUnread,
        JumpToLatest,
        TogglePin,
        ToggleSaved,
        CopyLink,
        OpenActions
    ]
);

/// How long a jump target stays highlighted (one shot, not an idle timer).
pub const HIGHLIGHT: std::time::Duration = std::time::Duration::from_millis(2000);

/// Key context of the timeline view.
pub const KEY_CONTEXT: &str = "Timeline";

/// Snippet cards the timeline keeps built at most.
const SNIPPET_CACHE_MAX: usize = 64;

/// What a message's attachment strip keeps between frames: where it is scrolled
/// and, per file, the focus of the tile (with its buttons) and of its surface.
#[derive(Default)]
struct Strip {
    scroll: ScrollHandle,
    focus: HashMap<domain::FileId, (FocusHandle, FocusHandle)>,
}

/// Most messages whose attachment strip keeps its fold or scroll state.
const ATTACHMENT_STATE_MAX: usize = 64;

/// The file is a tile of the strip; a clip or a code snippet keeps its own card.
fn tiled(f: &FileRef) -> bool {
    f.tombstone || (!clip::is_clip(f) && !files::previews_as_code(f))
}

/// A built snippet card and what it was built from.
struct CachedSnippet {
    preview: Arc<str>,
    lines: Option<u32>,
    size: u64,
    card: snippet::SnippetCard,
}

/// Completion callback of a caption fetch: the bytes, or why it failed.
pub type CaptionsDone = Box<dyn FnOnce(Result<Vec<u8>, String>, &mut App)>;

/// Space, Left, Right or M without modifiers.
fn clip_key_of(ev: &gpui::KeyDownEvent) -> Option<ClipKey> {
    let m = &ev.keystroke.modifiers;
    if m.platform || m.control || m.alt || m.shift || m.function {
        return None;
    }
    ClipKey::from_key(&ev.keystroke.key)
}

/// A clip card is a tab stop with the focus ring, but a click on it does not
/// take keyboard focus (the composer keeps it): reach it with Tab.
fn clip_card_focus(
    card: gpui::Stateful<gpui::Div>,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    card.tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
}

/// Completion callback of a clip download.
pub type ClipDone = Box<dyn FnOnce(Result<(), String>, &mut App)>;

/// Answer to [`TimelineSource::open_clip`]: the viewer opened, or it could
/// not and the clip comes back to play on in its card.
pub type ClipOpened = Box<dyn FnOnce(Result<(), crate::clip::ClipHandoff>, &mut App)>;

/// What the timeline needs from the session, so `components` does not depend on `parla`.
/// A link of a message that a plugin draws as a card under it.
#[derive(Clone, Debug)]
pub struct LinkPreview {
    /// The host-assigned id of this card's view; events name it.
    pub view: client_plugin_view::ViewId,
    pub url: SharedString,
    /// The display name of the plugin that draws it.
    pub plugin: SharedString,
    /// The links the card may open: what that plugin was granted.
    pub links: crate::plugin_view::LinkGate,
    pub state: LinkPreviewState,
}

#[derive(Clone, Debug)]
pub enum LinkPreviewState {
    /// The plugin is still rendering it.
    Loading,
    Ready(Arc<client_plugin_view::ViewTree>),
    /// It could not be rendered; the text says why in one line (may be empty).
    Failed(SharedString),
}

/// What the timeline keeps for the link previews of one message.
#[derive(Default)]
struct PreviewRow {
    /// See [`previews_signature`]; the row is laid out again when it changes.
    sig: u64,
    /// The host-kept state of each drawn view, by view id.
    uis: Vec<(client_plugin_view::ViewId, ViewUi)>,
}

/// Hash of what the height of a message's previews depends on: which views
/// there are, the state (and tree) of each and the pictures set for it.
fn previews_signature(previews: &[LinkPreview], cx: &App) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    previews.len().hash(&mut h);
    for p in previews {
        p.view.hash(&mut h);
        // A picture landing after the card was laid out changes its height.
        crate::plugin_images::revision(cx, &p.view).hash(&mut h);
        match &p.state {
            LinkPreviewState::Loading => 0u8.hash(&mut h),
            LinkPreviewState::Ready(tree) => (1u8, Arc::as_ptr(tree) as usize).hash(&mut h),
            LinkPreviewState::Failed(why) => (2u8, why).hash(&mut h),
        }
    }
    h.finish()
}

/// Work a source hands the timeline to run after the frame is drawn.
pub type AfterFrame = Box<dyn FnOnce(&mut App)>;

pub trait TimelineSource {
    /// The link previews of `m`: what the source has now. It starts loading
    /// the rest and notifies when one changes; the timeline asks again when
    /// the row is drawn (rows are drawn only while visible). Never polled.
    /// It only reads: drawing must not write the session, or every view
    /// that reads it is built again on every frame. Work it wants done
    /// (starting a render) is handed out by [`Self::link_preview_starter`].
    fn link_previews(&self, _m: &Message, _cx: &App) -> Vec<LinkPreview> {
        Vec::new()
    }
    /// The work `link_previews` queued, to run after the frame is drawn.
    /// `None` when there is none.
    fn link_preview_starter(&self, _cx: &App) -> Option<AfterFrame> {
        None
    }
    /// The user did something in the preview card `view`.
    fn link_preview_event(
        &mut self,
        _view: &client_plugin_view::ViewId,
        _event: client_plugin_view::ViewEvent,
        _cx: &mut App,
    ) {
    }
    /// The name of the previewer plugin that would draw a link of `m` that
    /// shows no card yet; the message's menu then offers to preview it.
    fn preview_offer(&self, _m: &Message, _cx: &App) -> Option<SharedString> {
        None
    }
    /// Draws cards for the links of `m` that show none yet (the menu's
    /// preview action); the source notifies when they change.
    fn preview_links(&mut self, _m: &Message, _cx: &mut App) {}
    /// The name of the plugin that can create an issue from `m` (its
    /// issue form); the message's menu then offers "Create issue from
    /// message" in that plugin's group.
    fn issue_offer(&self, _m: &Message, _cx: &App) -> Option<SharedString> {
        None
    }
    /// Opens that plugin's issue form filled in from `m`. Nothing is created
    /// until the user presses Create issue there and allows it.
    fn create_issue(&mut self, _m: &Message, _cx: &mut App) {}
    /// The message actions plugins add to `m`'s menu (each plugin's
    /// `[[message_actions]]`), in order; the menu lists the first
    /// [`MAX_PLUGIN_ACTIONS`](crate::message_actions::MAX_PLUGIN_ACTIONS).
    fn plugin_actions(
        &self,
        _m: &Message,
        _cx: &App,
    ) -> Vec<crate::message_actions::PluginMenuAction> {
        Vec::new()
    }
    /// The user picked plugin action `ix` (an index into
    /// [`Self::plugin_actions`]) on `m`.
    fn run_plugin_action(&mut self, _m: &Message, _ix: usize, _cx: &mut App) {}
    /// Sends `input` to the workspace (a pressed app control, a shortcut run
    /// from a message).
    fn interact(&mut self, _input: domain::Input, _cx: &mut App) {}
    /// The shortcuts apps offer on message `m`
    /// ([`Capabilities::app_shortcuts`](domain::Capabilities)), in order; the
    /// menu lists the first [`MAX_APP_SHORTCUTS`](crate::message_actions::MAX_APP_SHORTCUTS).
    fn message_shortcuts(&self, _m: &Message, _cx: &App) -> Vec<domain::AppShortcut> {
        Vec::new()
    }
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow>;
    /// The user collapsed the previews of `c` (kept by Parla only): images show
    /// as click-to-show cards and link previews wait behind "Show previews".
    fn previews_collapsed(&self, _c: &ConversationId, _cx: &App) -> bool {
        false
    }
    /// The thread under `root` is open in a panel: its summary pill shows the
    /// open state and the root row reads as selected.
    fn thread_open(&self, _root: &MessageId) -> bool {
        false
    }
    fn member(&self, u: &UserId) -> Option<&Member>;
    /// A number that changes whenever a member does (a status set or
    /// cleared, a profile edit), so the timeline looks for the next status
    /// expiry only then. `None` when the source does not track it: the
    /// timeline then looks on every notification.
    fn members_rev(&self) -> Option<u64> {
        None
    }
    /// A revision the source bumps whenever anything a timeline may show
    /// changes, other than the window itself (covered by
    /// [`MessageWindow::revision`]): members, names, call state, notices,
    /// link previews. `None` means unknown: the timeline then draws again on
    /// every notification.
    fn shown_rev(&self) -> Option<u64> {
        None
    }
    fn self_user(&self) -> Option<&UserId>;
    fn capabilities(&self) -> &Capabilities;
    /// The workspace session ended: dropped files are not uploaded.
    fn session_expired(&self) -> bool {
        false
    }
    /// The realtime connection is down: unsent messages wait as "Queued".
    fn offline(&self) -> bool {
        false
    }
    fn load_older(&mut self, c: ConversationId, cx: &mut App);
    /// The first history page of `c` failed to load (the pane offers Retry).
    fn history_failed(&self, _c: &ConversationId) -> bool {
        false
    }
    /// Requests the first history page of `c` again.
    fn retry_history(&mut self, _c: ConversationId, _cx: &mut App) {}
    /// Whether the message `_id` arrived by a live event, not with a history
    /// page or a reload: its row may fade in.
    fn arrived_live(&self, _id: &MessageId) -> bool {
        false
    }
    /// The message a jump (search hit, pin, ...) is bringing into view, if any.
    fn jump(&self) -> Option<&MessageId> {
        None
    }
    /// The read marker `c` had when it was opened, before opening marked it
    /// read (`None` inside: nothing was unread). `None` when the source does
    /// not track it; the timeline then reads the conversation's marker.
    fn opened_marker(&self, _c: &ConversationId) -> Option<Option<MessageTs>> {
        None
    }
    /// Leaves a detached window (opened by a jump) for the newest messages.
    fn jump_to_latest(&mut self, _c: ConversationId, _cx: &mut App) {}
    /// Jumps `c` to the first message at or after `at` (the start of a local
    /// day), fetching around it when the window does not hold it.
    fn jump_to_date(&mut self, _c: ConversationId, _at: MessageTs, _cx: &mut App) {}
    fn edit(&mut self, id: MessageId, text: String, cx: &mut App);
    fn delete(&mut self, id: MessageId, cx: &mut App);
    /// Deletes a file the user uploaded (`Capabilities::delete_files`); the
    /// file then shows as deleted. A source without files does nothing.
    fn delete_file(&mut self, _file: domain::FileId, _cx: &mut App) {}
    /// Adds (`add`) or removes the current user's reaction.
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App);
    /// Custom emoji of the workspace, for the picker.
    fn custom_emoji(&self) -> Vec<CustomEmoji>;
    /// The user group `id`, so a group mention shows its handle and is
    /// highlighted when the user is in it (none by default).
    fn user_group(&self, _id: &str) -> Option<&domain::UserGroup> {
        None
    }
    /// Image of the custom emoji `shortcode`, if the workspace has one. Called
    /// while rendering, so implementations must look it up, not copy the table.
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.custom_emoji()
            .into_iter()
            .find(|c| &*c.shortcode == shortcode)
            .map(|c| c.image)
    }
    /// Emoji used before in this workspace, newest first, for the picker's Recent row.
    fn recent_emoji(&self) -> Vec<EmojiRef> {
        Vec::new()
    }
    /// Parser for the provider's message markup (plain text by default).
    fn content(&self) -> Arc<dyn ContentParser> {
        Arc::new(PlainParser)
    }
    fn conversation(&self, _id: &ConversationId) -> Option<&Conversation> {
        None
    }
    /// The whole workspace, when the source holds it: names conversations
    /// like the header does.
    fn workspace_state(&self) -> Option<&domain::WorkspaceState> {
        None
    }
    fn provider_name(&self) -> &str {
        "provider"
    }
    /// Permalink to the message in the provider's own client, when it has one.
    fn web_url(&self, _id: &MessageId) -> Option<String> {
        None
    }
    fn open_conversation(&mut self, _id: ConversationId, _cx: &mut App) {}
    /// A live call is live in `c` (a call card may offer Join).
    fn has_live_call(&self, _c: &ConversationId) -> bool {
        false
    }
    /// Joins the live call of `c` (opens it per the call settings).
    fn join_live_call(&mut self, _c: ConversationId, _cx: &mut App) {}
    /// Opens the direct message with `user`, when there is one.
    fn open_direct(&mut self, _user: UserId, _cx: &mut App) {}
    /// Shows the profile of `user` (an author or a mention was clicked).
    fn open_profile(&mut self, _user: UserId, _cx: &mut App) {}
    /// Shows the user group `id` (a group mention was clicked).
    fn open_user_group(&mut self, _id: Arc<str>, _cx: &mut App) {}
    /// Downloads `file` through the provider (host-checked) into the downloads folder.
    fn download(&mut self, _file: &FileRef, _cx: &mut App) {}
    /// Opens the media viewer on `gallery` (an image or PDF was clicked). A
    /// source without a viewer downloads the file instead.
    fn open_media(&mut self, gallery: crate::media_viewer::Gallery, cx: &mut App) {
        if let Some(item) = gallery.current() {
            let file = item.file.clone();
            self.download(&file, cx);
        }
    }
    /// Opens the code viewer on the current file of `gallery` (a snippet's Open
    /// in viewer, or a code file was clicked). A source without a viewer
    /// downloads the file instead.
    fn open_code(&mut self, gallery: crate::media_viewer::Gallery, cx: &mut App) {
        if let Some(item) = gallery.current() {
            let file = item.file.clone();
            self.download(&file, cx);
        }
    }
    /// Opens list file `file` in the read-only list viewer. A source without
    /// one downloads the file instead.
    fn open_list(&mut self, file: &domain::FileRef, cx: &mut App) {
        self.download(file, cx);
    }
    /// Opens canvas file `file` in the read-only canvas viewer. A source
    /// without one downloads the file instead.
    fn open_canvas(&mut self, file: &domain::FileRef, cx: &mut App) {
        self.download(file, cx);
    }
    /// Opens the media viewer on the clip of `gallery`, playing on from
    /// `clip` (Open in viewer on a video clip), full screen when asked, then
    /// calls `done` with whether the viewer opened (`Err` gives the clip
    /// back). A source without a viewer gives it back at once.
    fn open_clip(
        &mut self,
        _gallery: crate::media_viewer::Gallery,
        clip: crate::clip::ClipHandoff,
        _full_screen: bool,
        done: ClipOpened,
        cx: &mut App,
    ) {
        done(Err(clip), cx)
    }
    /// Fetches a clip rendition through the provider (host-checked) into `dest`,
    /// then calls `done`. Not available by default.
    fn download_clip(&mut self, _url: RemoteUrl, _dest: PathBuf, done: ClipDone, cx: &mut App) {
        done(Err("clips cannot be fetched here".into()), cx);
    }
    /// Fetches a clip's captions through the provider (host-checked), at most
    /// `max_bytes` (the fetch stops past it), then calls `done`. Not available
    /// by default.
    fn fetch_captions(
        &mut self,
        _url: RemoteUrl,
        _max_bytes: u64,
        done: CaptionsDone,
        cx: &mut App,
    ) {
        // Never shown: a failed fetch shows the localized captions error.
        done(Err("unsupported".into()), cx);
    }
    /// Attaches local files to the draft of `c` (or its thread); they upload on Send.
    fn stage(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _paths: Vec<PathBuf>,
        _cx: &mut App,
    ) {
    }
    /// Latest download or upload result, shown as a toast.
    fn file_notice(&self) -> Option<FileNotice> {
        None
    }
    fn dismiss_file_notice(&mut self, _cx: &mut App) {}
    /// Re-queues the outgoing message `id` that failed to send.
    fn retry_send(&mut self, _id: ClientMsgId, _cx: &mut App) {}
    /// Discards the outgoing message `id` that failed to send.
    fn discard_send(&mut self, _id: ClientMsgId, _cx: &mut App) {}
    /// Pins (`pinned`) or unpins the message.
    fn set_pinned(&mut self, _id: MessageId, _pinned: bool, _cx: &mut App) {}
    /// Saves the message for later (`saved`) or removes it from the saved items.
    fn set_saved(&mut self, _id: MessageId, _saved: bool, _cx: &mut App) {}
    /// Marks everything from `id` on as unread again (the read marker moves before it).
    fn mark_unread(&mut self, _id: MessageId, _cx: &mut App) {}
    /// "Remind me about this" is offered: Parla keeps the reminders itself, or
    /// the provider keeps reminders about a message.
    fn can_remind(&self) -> bool {
        false
    }
    /// Adds a reminder about message `id`, due at `at` (unix seconds).
    fn remind_about(&mut self, _id: MessageId, _at: i64, _cx: &mut App) {}
    /// The zone reminder presets are read in (the Reminders view's); `None`
    /// uses the timeline's.
    fn reminder_zone(&self, _cx: &App) -> Option<TimeZone> {
        None
    }
    /// Reports where the user's attention is: this conversation, whether the
    /// view is pinned to the newest message and whether the window is active.
    fn focus(
        &mut self,
        _conversation: ConversationId,
        _at_bottom: bool,
        _window_active: bool,
        _cx: &mut App,
    ) {
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineEvent {
    /// The user asked to edit one of their own messages; the composer takes over.
    EditRequested { id: MessageId, text: String },
    /// The user asked to delete one of their own messages; the host opens the
    /// confirmation dialog. `text` is a plain, one-line, capped preview of
    /// the message and is empty when the message has no text (files only).
    DeleteRequested { id: MessageId, text: String },
    /// The user asked to delete one file of one of their own messages; the
    /// host opens the confirmation dialog (`ConfirmDialog::delete_file`).
    /// `name` is the file's title or name.
    DeleteFileRequested {
        id: MessageId,
        file: domain::FileId,
        name: String,
    },
    /// The menu's Forward: the host opens the forward dialog for the message.
    ForwardRequested { id: MessageId },
    /// The pending delete went away without an answer (the conversation or
    /// the selection changed); the host closes its confirmation dialog.
    DeleteCancelled,
    /// The user asked to open the thread under this root message.
    OpenThread(MessageId),
    /// The user asked for the message's conversation in a window of its own.
    OpenInNewWindow(MessageId),
}

/// A callback the empty-channel intro's suggestion card runs. The host builds
/// it (the window that owns the invite and edit dialogs); the timeline only
/// draws the card.
pub type ChannelIntroAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the empty-channel intro can do besides Share a file (which the
/// timeline owns). `None` hides that card, so a window without the dialog
/// never draws a dead control.
#[derive(Clone, Default)]
pub struct ChannelIntroActions {
    pub add_people: Option<ChannelIntroAction>,
    pub set_topic: Option<ChannelIntroAction>,
}

/// What the intro above an empty or new conversation shows.
struct IntroSubject {
    name: String,
    line: String,
    /// The peer for View profile; only a direct message has one.
    peer: Option<UserId>,
    /// `Some(private)` for a channel, `None` for a direct message or group.
    channel: Option<bool>,
}

fn is_own(m: &Message, me: Option<&UserId>) -> bool {
    m.author.is_some() && m.author.as_ref() == me && m.state == DeliveryState::Delivered
}

use domain::timeline::{RowKey, row_key};

/// How the list must change to follow a new message window.
#[derive(Debug, PartialEq, Eq)]
enum IdOps {
    Same,
    /// Nothing in common: start over (scroll position is lost).
    Reset,
    /// `(old range, new item count)` splices, applied in order.
    Splice(Vec<(std::ops::Range<usize>, usize)>),
}

/// The list edits that turn `old` into `new`, keeping the scroll position when
/// older pages are prepended, newer messages appended, or messages removed
/// (a delete in the middle, the top trimmed).
fn id_splices<T: PartialEq>(old: &[T], new: &[T]) -> IdOps {
    if old == new {
        return IdOps::Same;
    }
    if old.is_empty() || new.is_empty() {
        return IdOps::Reset;
    }
    // Prepend (and append): the old window sits inside the new one.
    if let Some(p) = new.iter().position(|i| *i == old[0])
        && new[p..].starts_with(old)
    {
        let mut ops = Vec::new();
        if p > 0 {
            ops.push((0..0, p));
        }
        let tail = p + old.len();
        if new.len() > tail {
            ops.push((tail..tail, new.len() - tail));
        }
        return IdOps::Splice(ops);
    }
    let mut ops = Vec::new();
    // Top trim (possibly with newer messages appended).
    let mut old = old;
    if let Some(q) = old.iter().position(|i| *i == new[0])
        && q > 0
        && new.starts_with(&old[q..])
    {
        ops.push((0..q, 0));
        let appended = new.len() - (old.len() - q);
        old = &old[q..];
        if appended > 0 {
            ops.push((old.len()..old.len(), appended));
        }
        return IdOps::Splice(ops);
    }
    // Anything else: replace the differing middle, keep both ends.
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(max_suffix);
    if prefix == 0 && suffix == 0 {
        return IdOps::Reset;
    }
    IdOps::Splice(vec![(
        prefix..old.len() - suffix,
        new.len() - suffix - prefix,
    )])
}

/// Hash of what a row's height depends on, so a notify that changed nothing
/// visible does not lay every row out again.
fn window_signature(msgs: &[Message]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for m in msgs {
        m.id.ts.0.hash(&mut h);
        // Grouping reads both, and they change no content identity.
        (m.notice, m.broadcast).hash(&mut h);
        m.edited.as_ref().map(|e| &e.0).hash(&mut h);
        crate::render_cache::hash_content_identity(m, &mut h);
        std::mem::discriminant(&m.state).hash(&mut h);
        m.author.as_ref().map(|a| &a.0).hash(&mut h);
        m.reply_count.hash(&mut h);
        m.files.len().hash(&mut h);
        m.pinned.hash(&mut h);
        m.saved.hash(&mut h);
        for r in m.reactions.iter() {
            (&r.emoji.shortcode, r.count, r.me).hash(&mut h);
        }
    }
    h.finish()
}

/// The open "Jump to a date" menu of a day divider.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DateMenu {
    /// Timestamp of the message whose row carries the divider.
    ix_ts: MessageTs,
    /// The `(year, month)` the calendar shows.
    view: (i16, i8),
}

pub struct Timeline<S: TimelineSource + 'static> {
    session: Entity<S>,
    conversation: ConversationId,
    clock: Clock,
    tz: TimeZone,
    list: ListState,
    ids: Vec<MessageId>,
    /// [`RowKey`] of each row of `ids`.
    keys: Vec<RowKey>,
    /// See [`window_signature`].
    sig: u64,
    /// The conversation, window revision (`None`: no window) and
    /// `has_more_before` last mirrored by [`Self::sync`].
    synced: Option<(ConversationId, Option<u64>, bool)>,
    /// The window and members revisions the status wake was armed for.
    status_seen: Option<(Option<u64>, u64)>,
    /// Dividers and grouping of each row, computed when the window changes.
    layout: Vec<RowLayout>,
    /// What sits above the first row. Only [`TopEdge::Intro`] is meaningful
    /// here: the timeline passes `pending: false` and `loading_older: false`,
    /// and `history_failed` changes outside the sync gate, so the loading,
    /// failed and empty panes keep their per-render checks.
    top: TopEdge,
    /// The read marker when the conversation was opened (`None` inside: nothing
    /// unread then). It stays put while reading; `None` outside: not captured yet.
    open_marker: Option<Option<MessageTs>>,
    /// The local date the day labels were computed for.
    leads_day: Option<jiff::civil::Date>,
    selected: Option<MessageId>,
    pending_delete: Option<MessageId>,
    /// With `pending_delete`: the file of that message the question is about
    /// (none when it is the whole message).
    pending_delete_file: Option<domain::FileId>,
    requested_older: Option<MessageId>,
    /// The view left the top since the last older-page request.
    older_retry: bool,
    /// The scroll reached the top since the view last left it.
    older_top_seen: bool,
    rendered: usize,
    cache: RenderCache,
    reaction_motion: ReactionMotion,
    /// The window's [`MessageWindow::loads`] last mirrored.
    loads: u64,
    /// Summary rows of the drawn thread roots (bounded, see [`SummaryCache`]).
    summaries: SummaryCache,
    /// Context lines of the drawn broadcast replies (bounded).
    broadcasts: BroadcastCache,
    code_font: SharedString,
    picker: Option<Entity<EmojiPicker>>,
    picker_target: Option<MessageId>,
    inline_images: InlineImages,
    revealed: HashSet<FileId>,
    /// The open conversation's previews are collapsed (copied from the source
    /// when it notifies, so a frame reads no map).
    collapsed: bool,
    /// Messages whose previews the user showed while the conversation is
    /// collapsed; dropped when the flag flips or the conversation changes.
    previews_revealed: HashSet<MessageId>,
    /// Snippet cards shown in full (the rest show their first lines). One id per snippet the
    /// user expanded in this view; ids are short and the set is dropped with the view.
    snippets_expanded: HashSet<FileId>,
    /// Messages whose attachments are folded under their header; at most
    /// [`ATTACHMENT_STATE_MAX`], emptied when it fills.
    folded: HashSet<MessageId>,
    /// The scroll position of each attachment strip drawn so far; at most
    /// [`ATTACHMENT_STATE_MAX`], emptied when it fills.
    strips: HashMap<MessageId, Strip>,
    /// Uploaded videos the user chose to play inline (shown as a compact row
    /// until then).
    videos_inline: HashSet<FileId>,
    /// Snippet cards already built from their file, so a repaint builds none (keyed by file,
    /// valid while the file's preview is the same text). Never more than
    /// [`SNIPPET_CACHE_MAX`]: the cache is emptied when it fills.
    snippet_cards: HashMap<FileId, CachedSnippet>,
    /// Snippet cards built so far (for tests).
    snippet_card_builds: usize,
    /// Times [`Self::sync`] mirrored the window, and times the status
    /// expiries were looked for (for tests).
    sync_passes: usize,
    /// The `(shown_rev, window revision, has_more_before)` the timeline last
    /// drew for or was notified with; a notification that leaves it alone
    /// does not draw again.
    notified: Option<(u64, Option<u64>, bool)>,
    /// Times the timeline was drawn (for tests).
    renders: usize,
    remeasured_rows: std::cell::Cell<usize>,
    status_scans: usize,
    /// Clips the user started; at most one holds a decoder.
    clips: HashMap<FileId, ClipController>,
    /// Clip rows painted since the last render, for the scroll-away sweep.
    clips_seen: HashSet<FileId>,
    upload_notice: Option<Vec<crate::upload::Refusal>>,
    focus: FocusHandle,
    /// The open clip's seek bar (one clip is open at a time).
    clip_seek_focus: FocusHandle,
    /// Last `(conversation, at_bottom, window_active)` sent to the source.
    reported: Option<(ConversationId, bool, bool)>,
    window_active: bool,
    activation: Option<gpui::Subscription>,
    /// Where the open menu was right-clicked, in window coordinates. `None`
    /// when More or the keyboard opened it: it hangs from the row then.
    menu_at: Option<gpui::Point<gpui::Pixels>>,
    /// Message whose context menu is open.
    menu: Option<MessageId>,
    /// The press that is starting closed that menu from outside: its More
    /// leaves it closed (`crate::menu_toggle`).
    menu_just_closed: crate::menu_toggle::JustClosed<MessageId>,
    /// The day divider whose "Jump to a date" menu is open.
    date_menu: Option<DateMenu>,
    /// The press that is starting closed the date menu from outside: the
    /// day divider's pill leaves it closed.
    date_menu_just_closed: crate::menu_toggle::JustClosed<MessageTs>,
    /// The date menu's first quick date, focused when it opens.
    date_first: FocusHandle,
    /// "Jump to a date" in the locale it was built for (rebuilt when the
    /// locale changes, not per row).
    jump_label: (Option<i18n::LanguageIdentifier>, SharedString),
    /// A menu or picker closed because its message left the window: the next
    /// render takes the focus back.
    refocus: bool,
    /// The message whose "Remind me" presets are open.
    remind_menu: Option<MessageId>,
    /// The first preset, focused when they open.
    remind_first: FocusHandle,
    /// Message under the pointer (shows its "..." button).
    hovered: Option<MessageId>,
    /// Message to scroll to and select once it is in the loaded window.
    reveal: Option<MessageId>,
    /// Jump target shown highlighted until the next selection or [`HIGHLIGHT`] passes.
    highlighted: Option<MessageId>,
    /// The message the composer is editing: its row is marked.
    editing: Option<MessageId>,
    /// The inline editor drawn in place of the edited message's body.
    inline: Option<(
        Entity<crate::inline_editor::InlineEditor>,
        gpui::Subscription,
    )>,
    /// Last jump this view acted on, so each jump is shown once.
    handled_jump: Option<MessageId>,
    highlight_timer: Option<gpui::Task<()>>,
    /// The one timer for the earliest status expiry among the loaded authors
    /// (the deadline in Unix seconds, and the task): rows read the clock when
    /// drawn, but a retained row only draws again when told to.
    status_wake: Option<(i64, gpui::Task<()>)>,
    follow_mode: gpui::FollowMode,
    open_url: Option<OpenUrl>,
    /// The rows' open conversation, open user and join live call callbacks: the
    /// same for every row, so built once instead of on each row's redraw.
    row_fns: Option<(
        OpenConversation,
        OpenUser,
        OpenConversation,
        crate::rich_text::OpenGroup,
        crate::rich_text::OnControl,
    )>,
    /// Row density, refreshed from the settings global (never read per row).
    density: settings::Density,
    /// `messages.show_avatars`, refreshed from the settings global.
    show_avatars: bool,
    /// The host's actions for the empty-channel intro's suggestion cards.
    channel_intro: ChannelIntroActions,
    /// Link previews drawn under messages, by message. Only messages of the
    /// loaded window that have previews are kept ([`Self::sync`] drops the
    /// rest), and per message only the views the source still returns.
    previews: HashMap<MessageId, PreviewRow>,
    /// Whether the source's queued work is already waiting for the end of
    /// the frame: the rows of one frame hand it over once.
    start_pending: Rc<std::cell::Cell<bool>>,
    /// The rows in motion, and the pill's run while it slides up.
    motion: Rows,
    pill: Option<Run>,
    /// The pending rows of the last sync, `true` when drawn dimmed: what a
    /// confirmation or a failure starts from.
    pending: HashMap<RowKey, bool>,
    /// The loaded window has been mirrored once: only later changes animate.
    shown: bool,
    /// Whether that window was detached from the live tail (`None` until it
    /// loaded).
    detached_seen: Option<bool>,
}

/// Background of a message that mentions the user; the selected surface wins.
fn mention_tint<T>(mention: bool, selected: bool, tint: T) -> Option<T> {
    (mention && !selected).then_some(tint)
}

impl<S: TimelineSource + 'static> EventEmitter<TimelineEvent> for Timeline<S> {}

impl<S: TimelineSource + 'static> Timeline<S> {
    pub fn new(
        session: Entity<S>,
        conversation: ConversationId,
        clock: Clock,
        cx: &mut Context<Self>,
    ) -> Self {
        let collapsed = session.read(cx).previews_collapsed(&conversation, cx);
        cx.observe(&session, |this, _, cx| {
            let passes = this.sync_passes;
            this.sync_collapsed(cx);
            this.sync(cx);
            this.arm_status_wake(cx);
            this.apply_jump(cx);
            this.apply_reveal(cx);
            // Draw only when something this timeline shows changed; the
            // helpers above notify themselves for their own state.
            let key = {
                let s = this.session.read(cx);
                let w = s.window(&this.conversation);
                s.shown_rev().map(|r| {
                    (
                        r,
                        w.map(MessageWindow::revision),
                        w.is_some_and(|w| w.has_more_before()),
                    )
                })
            };
            if key.is_none() || key != this.notified || this.sync_passes != passes {
                this.notified = key;
                cx.notify();
            }
        })
        .detach();
        // A language switch changes text widths: lay rows out again.
        cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.remeasure_all();
            cx.notify();
        })
        .detach();
        // A density, clock, avatar, image or code font change moves row
        // content or height: copy them once and lay rows out again.
        cx.observe_global::<settings::SettingsStore>(|this, cx| {
            let density = crate::density::current(cx);
            let mut changed = density != this.density;
            this.density = density;
            if let Some(d) = crate::live_settings::display(cx) {
                changed |= d.clock != this.clock
                    || d.inline_images != this.inline_images
                    || d.code_font != this.code_font
                    || d.show_avatars != this.show_avatars;
                this.clock = d.clock;
                this.inline_images = d.inline_images;
                this.code_font = d.code_font;
                this.show_avatars = d.show_avatars;
            }
            if changed {
                this.remeasure_all();
                cx.notify();
            }
        })
        .detach();
        // design: allow list overdraw estimate in pixels, a rendering heuristic and not chrome
        let list = ListState::new(0, ListAlignment::Bottom, px(400.0));
        list.set_follow_mode(gpui::FollowMode::Tail);
        let view = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            let top = ev.visible_range.start == 0 && ev.count > 0;
            let away = ev.visible_range.start > 0;
            let view = view.clone();
            // Deferred: the handler can run inside an update of the view itself.
            cx.defer(move |cx| {
                view.update(cx, |t, cx| {
                    if top {
                        // Reached by scrolling: a retry is allowed if the
                        // view was scrolled away since the last request.
                        let retry = std::mem::take(&mut t.older_retry);
                        if retry {
                            t.requested_older = None;
                        }
                        t.maybe_load_older(cx);
                        t.older_top_seen = true;
                    } else if away && std::mem::take(&mut t.older_top_seen) {
                        // A request that ended without moving the window
                        // (failed, empty) is asked again only after the
                        // user scrolls away from the top and back.
                        t.older_retry = true;
                    }
                    t.report_focus(cx);
                })
                .ok();
            });
        });
        let mut this = Self {
            session,
            conversation,
            clock,
            tz: crate::time_zone(cx),
            list,
            ids: Vec::new(),
            keys: Vec::new(),
            sig: 0,
            synced: None,
            status_seen: None,
            layout: Vec::new(),
            top: TopEdge::Loading,
            open_marker: None,
            leads_day: None,
            selected: None,
            pending_delete: None,
            pending_delete_file: None,
            requested_older: None,
            older_retry: false,
            older_top_seen: false,
            rendered: 0,
            cache: RenderCache::new(),
            reaction_motion: ReactionMotion::default(),
            loads: 0,
            summaries: SummaryCache::new(),
            broadcasts: BroadcastCache::new(),
            code_font: crate::live_settings::code_font(cx),
            picker: None,
            picker_target: None,
            inline_images: crate::live_settings::display(cx)
                .map_or(InlineImages::OnClick, |d| d.inline_images),
            revealed: HashSet::new(),
            collapsed,
            previews_revealed: HashSet::new(),
            snippets_expanded: HashSet::new(),
            videos_inline: HashSet::new(),
            folded: HashSet::new(),
            strips: HashMap::new(),
            snippet_cards: HashMap::new(),
            snippet_card_builds: 0,
            sync_passes: 0,
            notified: None,
            renders: 0,
            remeasured_rows: std::cell::Cell::new(0),
            status_scans: 0,
            clips: HashMap::new(),
            clips_seen: HashSet::new(),
            upload_notice: None,
            focus: cx.focus_handle(),
            clip_seek_focus: cx.focus_handle().tab_stop(true),
            reported: None,
            window_active: true,
            activation: None,
            menu: None,
            menu_at: None,
            menu_just_closed: Default::default(),
            date_menu: None,
            date_menu_just_closed: Default::default(),
            date_first: cx.focus_handle().tab_stop(true),
            jump_label: (None, SharedString::default()),
            refocus: false,
            remind_menu: None,
            remind_first: cx.focus_handle().tab_stop(true),
            hovered: None,
            reveal: None,
            highlighted: None,
            editing: None,
            inline: None,
            handled_jump: None,
            highlight_timer: None,
            status_wake: None,
            follow_mode: gpui::FollowMode::Tail,
            open_url: None,
            row_fns: None,
            density: crate::density::current(cx),
            show_avatars: crate::live_settings::display(cx).is_none_or(|d| d.show_avatars),
            channel_intro: ChannelIntroActions::default(),
            previews: HashMap::new(),
            start_pending: Rc::default(),
            motion: Rows::default(),
            pill: None,
            pending: HashMap::new(),
            shown: false,
            detached_seen: None,
        };
        this.sync(cx);
        this.arm_status_wake(cx);
        this.apply_jump(cx);
        this.schedule_focus_report(cx);
        this
    }

    fn schedule_focus_report(&self, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            view.update(cx, |t, cx| t.report_focus(cx)).ok();
        });
    }

    /// Tells the source about a change of conversation, scroll position
    /// (bottom or not) or window activation; unchanged state is not repeated.
    fn report_focus(&mut self, cx: &mut Context<Self>) {
        let now = (
            self.conversation.clone(),
            self.list.is_following_tail(),
            self.window_active,
        );
        if self.reported.as_ref() == Some(&now) {
            return;
        }
        self.reported = Some(now.clone());
        self.session
            .update(cx, |s, cx| s.focus(now.0, now.1, now.2, cx));
    }

    /// The selected message, if any.
    pub fn selected(&self) -> Option<&MessageId> {
        self.selected.as_ref()
    }

    /// Edits a message inline: `editor` takes the place of its body (and the
    /// row is marked) until it is replaced or cleared with `None`.
    pub fn set_inline_editor(
        &mut self,
        editor: Option<Entity<crate::inline_editor::InlineEditor>>,
        cx: &mut Context<Self>,
    ) {
        self.editing = editor.as_ref().map(|e| e.read(cx).message().clone());
        self.inline = editor.map(|e| {
            let sub = cx.subscribe(&e, |this, _, ev, cx| {
                if matches!(ev, crate::inline_editor::InlineEditEvent::Resized) {
                    this.remeasure_all();
                    cx.notify();
                }
            });
            (e, sub)
        });
        self.remeasure_all();
        cx.notify();
    }

    /// Marks the message the composer is editing (`None` clears it): its row
    /// shows the "Editing" chip and scrolls into view, without being
    /// selected. Replaces any inline editor.
    pub fn set_editing(&mut self, id: Option<MessageId>, cx: &mut Context<Self>) {
        self.inline = None;
        self.editing = id;
        self.remeasure_all();
        if let Some(ix) = self
            .editing
            .as_ref()
            .and_then(|id| self.ids.iter().position(|i| i == id))
        {
            self.list.scroll_to_reveal_item(ix);
        }
        cx.notify();
    }

    /// Whether something in the timeline takes Escape itself: the message
    /// actions menu, the "Remind me" presets, an inline editor or a picker.
    pub fn has_open_overlay(&self) -> bool {
        self.menu.is_some()
            || self.remind_menu.is_some()
            || self.inline.is_some()
            || self.picker.is_some()
    }

    /// The open inline editor, if a message is being edited in place.
    pub fn inline_editor(&self) -> Option<&Entity<crate::inline_editor::InlineEditor>> {
        self.inline.as_ref().map(|(e, _)| e)
    }

    /// The jump target currently highlighted, if any.
    pub fn highlighted(&self) -> Option<&MessageId> {
        self.highlighted.as_ref()
    }

    /// True while the view shows a window detached from the newest messages.
    pub fn is_detached(&self, cx: &App) -> bool {
        self.src(cx)
            .window(&self.conversation)
            .is_some_and(|w| !w.is_live())
    }

    /// After the user sends: back to the newest messages (leaving a detached
    /// window) and following the tail again, so the sent row shows even when
    /// the list was scrolled up or a row grew after it was laid out.
    pub fn follow_latest(&mut self, cx: &mut Context<Self>) {
        if self.is_detached(cx) {
            self.jump_to_latest(cx);
        }
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.follow_mode = gpui::FollowMode::Tail;
        cx.notify();
    }

    /// Leaves a detached window for the newest messages.
    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        let c = self.conversation.clone();
        self.highlighted = None;
        self.highlight_timer = None;
        self.session.update(cx, |s, cx| s.jump_to_latest(c, cx));
        cx.notify();
    }

    pub fn set_open_url(&mut self, open_url: OpenUrl) {
        self.open_url = Some(open_url);
    }

    /// Sets what the empty-channel intro's Add people and Set a topic cards
    /// do; `None` hides a card.
    pub fn set_channel_intro_actions(
        &mut self,
        actions: ChannelIntroActions,
        cx: &mut Context<Self>,
    ) {
        self.channel_intro = actions;
        cx.notify();
    }

    fn jump_to_latest_action(&mut self, _: &JumpToLatest, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_detached(cx) {
            self.jump_to_latest(cx);
        }
    }

    /// The earliest future moment a clock-derived text of the window changes:
    /// a status expiry among its authors, a thread summary's next relative time
    /// step or the next local midnight.
    fn next_status_expiry(&self, cx: &App) -> Option<i64> {
        let s = self.src(cx);
        let w = s.window(&self.conversation)?;
        domain::timeline::next_change(
            w,
            |u| s.member(u),
            s.capabilities().threads,
            crate::now_secs(cx),
            &self.tz,
        )
    }

    /// Keeps one timer on the earliest status expiry: when it fires the rows
    /// draw again without that status. Nothing runs while no status expires
    /// (and nothing in frozen screenshots). The authors are searched again
    /// only when the window or a member changed, or the timer fired.
    fn arm_status_wake(&mut self, cx: &mut Context<Self>) {
        let frozen = crate::motion(cx) == crate::Motion::Frozen;
        let seen = {
            let s = self.src(cx);
            let rev = s.window(&self.conversation).map(MessageWindow::revision);
            s.members_rev().map(|members| (rev, members))
        };
        if !frozen && seen.is_some() && seen == self.status_seen {
            return;
        }
        self.status_seen = seen.filter(|_| !frozen);
        let next = if frozen {
            None
        } else {
            self.status_scans += 1;
            self.next_status_expiry(cx)
        };
        if self.status_wake.as_ref().map(|(at, _)| *at) == next {
            return;
        }
        self.status_wake = next.map(|at| {
            let wait = std::time::Duration::from_secs(
                u64::try_from(at - crate::now_secs(cx)).unwrap_or(0),
            );
            (
                at,
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |t, cx| {
                        t.status_wake = None;
                        t.status_seen = None;
                        // Draw only when the deadline really passed.
                        if at <= crate::now_secs(cx) {
                            // A new day: dividers and their labels again.
                            t.sync(cx);
                            t.remeasure_all();
                            t.arm_status_wake(cx);
                            cx.notify();
                        } else {
                            t.arm_status_wake(cx);
                        }
                    })
                    .ok();
                }),
            )
        });
    }

    /// Scrolls to a new jump target of this conversation and highlights it once.
    fn apply_jump(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.src(cx).jump().cloned() else {
            return;
        };
        if id.conversation != self.conversation || self.handled_jump.as_ref() == Some(&id) {
            return;
        }
        self.handled_jump = Some(id.clone());
        self.reveal(id.clone(), cx);
        self.highlighted = Some(id);
        self.highlight_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIGHLIGHT).await;
            this.update(cx, |t, cx| {
                t.highlighted = None;
                t.highlight_timer = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Scrolls to `id` and selects it. When it is older than the loaded
    /// window, older pages load until it shows up or history runs out.
    pub fn reveal(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.reveal = Some(id);
        self.apply_reveal(cx);
    }

    fn apply_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.reveal.clone() else {
            return;
        };
        if id.conversation != self.conversation {
            self.reveal = None;
            return;
        }
        if let Some(ix) = self.ids.iter().position(|i| *i == id) {
            self.reveal = None;
            self.select(Some(id), cx);
            self.list.scroll_to(gpui::ListOffset {
                item_ix: ix,
                offset_in_item: px(0.0),
            });
            return;
        }
        let more = self
            .src(cx)
            .window(&self.conversation)
            .is_some_and(|w| w.has_more_before());
        if more {
            self.requested_older = None;
            self.maybe_load_older(cx);
        } else if !self.ids.is_empty() {
            // History is exhausted and the message is not in it. (An empty
            // window may still be loading, so the request waits.)
            self.reveal = None;
        }
    }

    /// Marks `id` and everything after it unread.
    pub fn mark_unread(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.menu = None;
        // The "New" divider moves to the marked message.
        if let Some(w) = self.src(cx).window(&self.conversation) {
            let before = w
                .messages()
                .iter()
                .take_while(|m| m.id != id)
                .last()
                .map(|m| m.id.ts.clone())
                .or_else(|| Some(id.ts.just_before()));
            self.open_marker = Some(before);
        }
        self.session.update(cx, |s, cx| s.mark_unread(id, cx));
        let divider = self.new_divider_at();
        self.recompute_layout(cx);
        if self.new_divider_at() != divider {
            self.start_divider(cx);
        }
        self.remeasure_all();
        cx.notify();
    }

    fn mark_unread_action(&mut self, _: &MarkUnread, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.mark_unread(id, cx);
        }
    }

    /// Font family of code spans (`buffer_font_family`).
    pub fn set_code_font(&mut self, family: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.code_font = family.into();
        self.remeasure_all();
        cx.notify();
    }

    /// `messages.inline_images`: how image files preview in the timeline.
    pub fn set_inline_images(&mut self, mode: InlineImages, cx: &mut Context<Self>) {
        self.inline_images = mode;
        self.remeasure_all();
        cx.notify();
    }

    /// Attaches dropped files (or the paths of any other attach route) to this conversation's draft.
    /// Files over 1 GB are refused; the reason is kept in [`Self::upload_notice`].
    pub fn drop_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.src(cx).session_expired() {
            return;
        }
        let planned = crate::upload::plan(&paths);
        self.upload_notice = (!planned.refused.is_empty()).then_some(planned.refused);
        if !planned.accepted.is_empty() {
            let c = self.conversation.clone();
            let n = planned.accepted.len();
            let ok: Vec<PathBuf> = planned
                .accepted
                .into_iter()
                .filter_map(|u| u.path().map(std::path::Path::to_path_buf))
                .collect();
            debug_assert_eq!(ok.len(), n, "a planned upload is always a path");
            self.session.update(cx, |s, cx| s.stage(c, None, ok, cx));
        }
        cx.notify();
    }

    /// Why the last attach was (partly) refused, if it was.
    pub fn upload_notice(&self, l: &i18n::Localizer) -> Option<String> {
        self.upload_notice
            .as_ref()
            .map(|r| crate::upload::refusals_text(r, l))
    }

    /// Opens the file picker and attaches the chosen files to the draft.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update(cx, |t, cx| t.drop_paths(paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Swaps an uploaded video's compact row for the player and starts it.
    pub fn play_inline(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        self.videos_inline.insert(f.id.clone());
        self.clip_click(f, msg, cx);
    }

    fn clip_click(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        if !self.clips.contains_key(&f.id) {
            // One decoder at a time keeps memory bounded.
            for c in self.clips.values_mut() {
                c.release();
            }
            self.clips.retain(|_, c| *c.state() != ClipState::Poster);
            let mut c = ClipController::new(
                &f,
                &settings::paths::cache_dir(),
                Box::new(crate::platform::new_player),
            );
            c.set_on(self.clip_handler(f.clone(), msg.clone(), cx));
            self.clips.insert(f.id.clone(), c);
        }
        self.clips_seen.insert(f.id.clone());
        let Some(ctl) = self.clips.get_mut(&f.id) else {
            return;
        };
        match ctl.click() {
            ClipAction::None => {}
            ClipAction::OpenInBrowser => {
                if let Some(url) = self.src(cx).web_url(&msg)
                    && let crate::links::LinkAction::OpenExternal(u) = crate::links::open_link(&url)
                {
                    cx.open_url(&u);
                }
            }
            ClipAction::Download { url, dest } => {
                let view = cx.entity().downgrade();
                let id = f.id.clone();
                self.session.update(cx, |s, cx| {
                    s.download_clip(
                        url,
                        dest,
                        Box::new(move |r, cx| {
                            view.update(cx, |t, cx| t.clip_downloaded(id, r, cx)).ok();
                        }),
                        cx,
                    )
                });
            }
        }
        cx.notify();
    }

    fn clip_downloaded(&mut self, id: FileId, r: Result<(), String>, cx: &mut Context<Self>) {
        if let Some(c) = self.clips.get_mut(&id) {
            match r {
                Ok(()) => c.downloaded(),
                Err(e) => c.download_failed(e),
            }
            self.remeasure_all();
            cx.notify();
        }
    }

    /// Runs a clip control from the card.
    /// Runs a clip control from the card; returns whether it applied.
    fn clip_control(
        &mut self,
        f: FileRef,
        msg: MessageId,
        control: ClipControl,
        cx: &mut Context<Self>,
    ) -> bool {
        match control {
            ClipControl::PlayPause => {
                self.clip_click(f, msg, cx);
                return true;
            }
            ClipControl::Key(k) => return self.clip_key(f, msg, k, cx),
            ClipControl::OpenInViewer | ClipControl::FullScreen => {
                let full = control == ClipControl::FullScreen;
                return self.clip_to_viewer(f, msg, full, cx);
            }
            _ => {}
        }
        let Some(ctl) = self.clips.get_mut(&f.id) else {
            return false;
        };
        if control == ClipControl::Captions {
            if let Some(url) = ctl.toggle_captions() {
                self.fetch_captions(f.id.clone(), url, cx);
            }
            self.remeasure_all();
        } else if !ctl.adjust(control) {
            return false;
        }
        cx.notify();
        true
    }

    /// Hands an open video clip to the media viewer at its position (full
    /// screen when asked). The card goes back to its poster first, so one
    /// decoder plays at a time; when the viewer cannot open, the clip comes
    /// back and plays on in the card from where it was.
    fn clip_to_viewer(
        &mut self,
        f: FileRef,
        msg: MessageId,
        full_screen: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(c) = self.clips.get_mut(&f.id) else {
            return false;
        };
        let Some(clip) = c.handoff() else {
            return false;
        };
        c.release();
        self.remeasure_all();
        cx.notify();
        let id = f.id.clone();
        let g = self.single(f, msg, cx);
        let view = cx.entity().downgrade();
        let done: ClipOpened = Box::new(move |r, cx| {
            let Err(clip) = r else { return };
            // Deferred: a source may answer at once, inside this update.
            cx.defer(move |cx| {
                view.update(cx, |t, cx| t.clip_back(&id, clip, cx)).ok();
            });
        });
        self.session
            .update(cx, |s, cx| s.open_clip(g, clip, full_screen, done, cx));
        true
    }

    /// The viewer could not take the clip: it plays on in its card.
    fn clip_back(&mut self, id: &FileId, clip: crate::clip::ClipHandoff, cx: &mut Context<Self>) {
        if let Some(c) = self.clips.get_mut(id) {
            c.resume(clip);
            self.remeasure_all();
            cx.notify();
        }
    }

    /// A key on a focused clip card; returns whether it applied, so an unused
    /// Left or Right still reaches the timeline.
    fn clip_key(
        &mut self,
        f: FileRef,
        msg: MessageId,
        key: ClipKey,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == ClipKey::PlayPause {
            self.clip_click(f, msg, cx);
            return true;
        }
        let applied = self.clips.get_mut(&f.id).is_some_and(|c| c.key(key));
        if applied {
            cx.notify();
        }
        applied
    }

    /// The control handler a clip keeps for its open life: built once, so a
    /// frame clones no file or message.
    fn clip_handler(
        &self,
        f: FileRef,
        msg: MessageId,
        cx: &mut Context<Self>,
    ) -> clip::OnClipControl {
        let this = cx.entity().downgrade();
        Rc::new(move |control, _: &mut Window, cx: &mut App| {
            this.update(cx, |t, cx| {
                t.clip_control(f.clone(), msg.clone(), control, cx)
            })
            .unwrap_or(false)
        })
    }

    /// Fetches a clip's captions (at most [`clip_vtt::MAX_BYTES`], capped while
    /// streaming, kept in memory only), then parses them off the UI thread.
    fn fetch_captions(&mut self, id: FileId, url: RemoteUrl, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.session.update(cx, |s, cx| {
            s.fetch_captions(
                url,
                clip_vtt::MAX_BYTES as u64,
                // Deferred: a source may answer at once, inside this update.
                Box::new(move |r, cx| {
                    cx.defer(move |cx| {
                        view.update(cx, |t, cx| match r {
                            Ok(bytes) => t.load_captions(id, bytes, cx),
                            Err(_) => t.captions_failed(&id, cx),
                        })
                        .ok();
                    });
                }),
                cx,
            )
        });
    }

    fn load_captions(&mut self, id: FileId, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let parse = cx.background_spawn(async move {
            (bytes.len() <= clip_vtt::MAX_BYTES)
                .then(|| clip_vtt::parse(&String::from_utf8_lossy(&bytes)))
        });
        cx.spawn(async move |this, cx| {
            let cues = parse.await;
            this.update(cx, |t, cx| match cues {
                Some(cues) => {
                    if let Some(c) = t.clips.get_mut(&id) {
                        c.captions_loaded(cues);
                        t.remeasure_all();
                        cx.notify();
                    }
                }
                None => t.captions_failed(&id, cx),
            })
            .ok();
        })
        .detach();
    }

    fn captions_failed(&mut self, id: &FileId, cx: &mut Context<Self>) {
        if let Some(c) = self.clips.get_mut(id) {
            c.captions_failed();
            self.remeasure_all();
            cx.notify();
        }
    }

    /// Moves keyboard focus to the open clip's seek bar.
    pub fn focus_clip_seek(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.clip_seek_focus, cx);
    }

    /// Puts a ready controller on a clip card, as a click and a download would.
    /// For fixtures and tests (a scripted player, a staged position).
    pub fn insert_clip(
        &mut self,
        f: FileRef,
        msg: MessageId,
        mut ctl: ClipController,
        cx: &mut Context<Self>,
    ) {
        let id = f.id.clone();
        ctl.set_on(self.clip_handler(f, msg, cx));
        // Seen, so the first render's sweep keeps it.
        self.clips_seen.insert(id.clone());
        self.clips.insert(id, ctl);
        self.remeasure_all();
        cx.notify();
    }

    /// Pauses clips whose rows were not painted since the last render and drops
    /// their decoders (a download in flight is kept).
    fn sweep_clips(&mut self) {
        // Cleared, not replaced, so the set keeps its room between frames.
        let seen = &self.clips_seen;
        self.clips.retain(|id, c| {
            if seen.contains(id) {
                return true;
            }
            c.scrolled_away();
            if *c.state() == ClipState::Downloading {
                return true;
            }
            c.release();
            false
        });
        self.clips_seen.clear();
    }

    fn file_click(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        if self.collapsed
            && clip::is_clip(&f)
            && !self.revealed.contains(&f.id)
            && !self.clips.contains_key(&f.id)
        {
            // A collapsed clip is a click-to-show card first.
            self.revealed.insert(f.id.clone());
            self.remeasure_all();
            cx.notify();
            return;
        }
        if clip::is_clip(&f) {
            return self.clip_click(f, msg, cx);
        }
        if self.effective_inline() == InlineImages::OnClick
            && f.kind == domain::FileKind::Image
            && !f.tombstone
            && !self.revealed.contains(&f.id)
            && files::inline_source(&f).is_some()
        {
            self.revealed.insert(f.id.clone());
            self.remeasure_all();
            cx.notify();
        } else if let Some(g) = self.gallery(&f, &msg, cx) {
            self.session.update(cx, |s, cx| s.open_media(g, cx));
        } else if f.kind == domain::FileKind::List && !f.tombstone {
            self.session.update(cx, |s, cx| s.open_list(&f, cx));
        } else if f.kind == domain::FileKind::Canvas && !f.tombstone {
            self.session.update(cx, |s, cx| s.open_canvas(&f, cx));
        } else if crate::code_viewer::is_code(&f) {
            self.open_code(f, msg, cx);
        } else if !f.tombstone {
            self.session.update(cx, |s, cx| s.download(&f, cx));
        }
    }

    /// "N attachments", the fold toggle and Download all.
    #[allow(clippy::too_many_arguments)]
    fn attachments_header(
        &self,
        ix: usize,
        id: &MessageId,
        files: &Arc<[FileRef]>,
        folded: bool,
        colors: &themes::ThemeColors,
        l: &i18n::Localizer,
        cx: &Context<Self>,
    ) -> gpui::Div {
        use themes::metrics::*;
        let (icon, toggle_label) = if folded {
            (IconName::ChevRight, t!(l, "file-attachments-show"))
        } else {
            (IconName::ChevDown, t!(l, "file-attachments-hide"))
        };
        let this = cx.entity().downgrade();
        let target = id.clone();
        let toggle = crate::controls::icon_button_sized(
            ("attachments-toggle", ix),
            icon,
            toggle_label.into_owned(),
            crate::controls::IconButtonSize::Small,
            colors,
            move |_, cx| {
                cx.stop_propagation();
                this.update(cx, |t, cx| t.toggle_attachments(target.clone(), cx))
                    .ok();
            },
        )
        .debug_selector(|| "attachments-toggle".into());
        let mut header = div()
            .debug_selector(|| "attachments-header".into())
            .flex()
            .items_center()
            .gap(SPACE_4)
            .pt(SPACE_2)
            .text_size(FONT_SIZE_XS)
            .text_color(colors.text_muted)
            .child(t!(l, "file-attachments", count = files.len() as i64).into_owned())
            .child(toggle);
        if files.iter().any(|f| !f.tombstone && f.download.is_some()) {
            let files = files.clone();
            let label: SharedString = t!(l, "file-download-all").into_owned().into();
            let all = div()
                .id(("attachments-download-all", ix))
                .debug_selector(|| "attachments-download-all".into())
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .cursor_pointer()
                .text_color(colors.text_accent)
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .child(label);
            header = header.child(crate::controls::on_activate(all, cx, move |this, _, cx| {
                cx.stop_propagation();
                for f in files
                    .iter()
                    .filter(|f| !f.tombstone && f.download.is_some())
                {
                    this.session.update(cx, |s, cx| s.download(f, cx));
                }
            }));
        }
        header
    }

    /// Folds or unfolds the attachments of message `id`.
    pub fn toggle_attachments(&mut self, id: MessageId, cx: &mut Context<Self>) {
        if !self.folded.remove(&id) {
            if self.folded.len() >= ATTACHMENT_STATE_MAX {
                self.folded.clear();
            }
            self.folded.insert(id);
        }
        self.remeasure_all();
        cx.notify();
    }

    /// The row of tiles of message `id`, with arrows while it overflows.
    /// Only the tiles near its viewport load their picture.
    #[allow(clippy::too_many_arguments)]
    fn attachment_strip(
        &mut self,
        tiles: &[(usize, &FileRef)],
        id: &MessageId,
        row_key: usize,
        theme: &themes::Theme,
        l: &i18n::Localizer,
        delivered: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        use themes::metrics::*;
        if self.strips.len() >= ATTACHMENT_STATE_MAX && !self.strips.contains_key(id) {
            self.strips.clear();
        }
        let state = self.strips.entry(id.clone()).or_default();
        let handle = state.scroll.clone();
        let focus: Vec<(FocusHandle, FocusHandle)> = tiles
            .iter()
            .map(|(_, f)| {
                let handles = state
                    .focus
                    .entry(f.id.clone())
                    .or_insert_with(|| (cx.focus_handle(), cx.focus_handle()));
                handles.clone()
            })
            .collect();
        let mut viewport = handle.bounds().size.width;
        if viewport <= px(0.0) {
            // Not painted yet (the list state is borrowed while rows render, so
            // it cannot be asked): the window bounds the strip.
            viewport = window.viewport_size().width;
        }
        let viewport = viewport.as_f32();
        let mut x = handle.offset().x.as_f32();
        // Tabbing to a clipped tile brings it into view; a pointer scroll is
        // left where the user put it.
        let keyboard = window.last_input_was_keyboard();
        if keyboard
            && let Some(n) = focus
                .iter()
                .position(|(tile, _)| tile.contains_focused(window, cx))
        {
            let left = n as f32 * strip::step();
            let right = left + LAYOUT_ATTACHMENT_TILE_WIDTH.as_f32();
            let shown = x.min(-left).max(viewport - right);
            if shown != x {
                x = shown;
                handle.set_offset(gpui::point(px(x), handle.offset().y));
            }
        }
        let content = strip::content_width(tiles.len());
        let near = strip::visible(x, viewport, tiles.len());
        let mut row = div()
            .id(("attachment-strip", row_key))
            .flex()
            .gap(SPACE_4)
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle);
        for (n, &(fi, f)) in tiles.iter().enumerate() {
            let card = files::card_with(
                f,
                self.effective_inline(),
                self.revealed.contains(&f.id),
                false,
            );
            let key = row_key.wrapping_mul(64).wrapping_add(fi);
            let sel = f.id.0.clone();
            let mut surface = strip::tile(&card, theme, l, ("file-card", key), near.contains(&n));
            let wrap = div()
                .debug_selector(move || format!("file-card-{sel}"))
                .group("attachment-tile")
                .track_focus(&focus[n].0)
                .relative()
                .flex_none()
                .w(LAYOUT_ATTACHMENT_TILE_WIDTH)
                .h(LAYOUT_ATTACHMENT_TILE_HEIGHT);
            if card == files::Card::Tombstone {
                row = row.child(wrap.child(surface));
                continue;
            }
            let (file, msg, key_file, key_msg) = (f.clone(), id.clone(), f.clone(), id.clone());
            surface = surface
                .cursor_pointer()
                .track_focus(&focus[n].1.clone().tab_stop(true))
                .relative()
                // Over the picture: a ring on the tile itself paints under it.
                .children((keyboard && focus[n].1.is_focused(window)).then(|| {
                    div()
                        .debug_selector(|| "attachment-focus-ring".into())
                        .absolute()
                        .inset_0()
                        .rounded(RADIUS_MD)
                        .shadow(crate::controls::ring(theme.colors()))
                }))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(f.display_name().to_string()))
                .on_action(cx.listener(move |this, _: &OpenActions, _, cx| {
                    this.file_click(key_file.clone(), key_msg.clone(), cx);
                    cx.stop_propagation();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.file_click(file.clone(), msg.clone(), cx)
                }));
            let mut actions = div()
                .absolute()
                .top(SPACE_2)
                .right(SPACE_2)
                .flex()
                .gap(SPACE_2);
            if f.download.is_some() {
                let (this, f2) = (cx.entity().downgrade(), f.clone());
                let file_id = f.id.0.clone();
                actions = actions.child(
                    strip::action(
                        ("file-download", key),
                        IconName::Download,
                        t!(l, "file-download").into_owned().into(),
                        theme,
                        move |_, cx| {
                            cx.stop_propagation();
                            this.update(cx, |t, cx| {
                                t.session.update(cx, |s, cx| s.download(&f2, cx))
                            })
                            .ok();
                        },
                    )
                    .debug_selector(move || format!("file-download-{file_id}")),
                );
            }
            if delivered {
                let (this, target) = (cx.entity().downgrade(), id.clone());
                let file_id = f.id.0.clone();
                actions = actions.child(
                    strip::action(
                        ("file-more", key),
                        IconName::More,
                        t!(l, "message-actions-more").into_owned().into(),
                        theme,
                        move |_, cx| {
                            cx.stop_propagation();
                            this.update(cx, |t, cx| {
                                // This press closed the menu: leave it closed.
                                if !t.menu_just_closed.take(&target) {
                                    t.open_menu(target.clone(), cx)
                                }
                            })
                            .ok();
                        },
                    )
                    .debug_selector(move || format!("file-more-{file_id}")),
                );
            }
            let wrap = wrap.child(surface).child(actions);
            row = row.child(wrap);
        }
        let mut strip_box = div()
            .group("attachment-strip")
            .relative()
            .w_full()
            .py(SPACE_2)
            .child(row);
        let arrows = [
            (false, x < -0.5, "attachments-prev", IconName::ChevLeft),
            (
                true,
                -x + viewport < content - 0.5,
                "attachments-next",
                IconName::ChevRight,
            ),
        ];
        for (forward, show, name, icon) in arrows {
            if !show {
                continue;
            }
            let label = if forward {
                t!(l, "file-scroll-next")
            } else {
                t!(l, "file-scroll-previous")
            };
            let (handle, this) = (handle.clone(), cx.entity().downgrade());
            let colors = theme.colors();
            let ring = crate::controls::focus_style(colors);
            let arrow = crate::controls::icon_button_sized(
                (name, row_key),
                icon,
                label.into_owned(),
                crate::controls::IconButtonSize::Large,
                colors,
                move |_, cx| {
                    cx.stop_propagation();
                    let x = strip::page(handle.offset().x.as_f32(), viewport, content, forward);
                    handle.set_offset(gpui::point(px(x), handle.offset().y));
                    this.update(cx, |_, cx| cx.notify()).ok();
                },
            )
            .debug_selector(move || name.into())
            .bg(colors.elevated_surface_background)
            .opacity(0.0)
            .group_hover("attachment-strip", |s| s.opacity(1.0))
            .focus_visible(move |s| ring(s).opacity(1.0));
            let side = div()
                .absolute()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(arrow);
            strip_box = strip_box.child(if forward {
                side.right(SPACE_2)
            } else {
                side.left(SPACE_2)
            });
        }
        strip_box
    }

    /// The viewer gallery a click on `f` opens: the images of the loaded window.
    fn gallery(
        &self,
        f: &FileRef,
        msg: &MessageId,
        cx: &App,
    ) -> Option<crate::media_viewer::Gallery> {
        if !crate::media_viewer::viewable(f) {
            return None;
        }
        let l = i18n::gpui::localizer(cx);
        let src = self.src(cx);
        let window = src.window(&self.conversation)?;
        let g = crate::media_viewer::Gallery::from_window(window, msg, &f.id, |u| {
            crate::message_row::author_name(u.and_then(|u| src.member(u)), &l)
        })?;
        Some(self.placed(g, cx))
    }

    /// Opens the code viewer on file `f` of message `msg` (Open in viewer on a
    /// snippet, or a click on a code file).
    fn open_code(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        let g = self.single(f, msg, cx);
        self.session.update(cx, |s, cx| s.open_code(g, cx));
    }

    /// A viewer gallery of file `f` of message `msg` alone, named after its
    /// author and place.
    fn single(&self, f: FileRef, msg: MessageId, cx: &App) -> crate::media_viewer::Gallery {
        let sender = {
            let l = i18n::gpui::localizer(cx);
            let src = self.src(cx);
            let author = src
                .window(&self.conversation)
                .and_then(|w| w.messages().iter().find(|m| m.id == msg))
                .and_then(|m| m.author.clone());
            crate::message_row::author_name(author.as_ref().and_then(|u| src.member(u)), &l)
        };
        let item = crate::media_viewer::ViewerItem {
            file: f,
            message: msg,
            sender,
            created: None,
        };
        self.placed(crate::media_viewer::Gallery::new(vec![item], 0), cx)
    }

    /// Opens the lines a file link's preview shows in the code viewer, as a
    /// text of message `msg` (nothing is fetched again).
    fn open_preview_code(
        &mut self,
        code: crate::plugin_view::PreviewCode,
        msg: MessageId,
        cx: &mut Context<Self>,
    ) {
        let text: Arc<str> = Arc::from(code.text);
        let file = FileRef {
            id: domain::FileId(Arc::from(format!("{}/{}", msg.ts.0, code.name))),
            name: Arc::from(code.name),
            title: None,
            mime: Arc::from("text/plain"),
            size: text.len() as u64,
            kind: domain::FileKind::Other,
            thumbs: Arc::from([]),
            animated: Arc::from([]),
            download: None,
            lines: Some(text.lines().count() as u32),
            preview: Some(text),
            video: None,
            tombstone: false,
            ext: domain::ProviderExt::none(),
        };
        let sender = {
            let l = i18n::gpui::localizer(cx);
            let src = self.src(cx);
            let author = src
                .window(&self.conversation)
                .and_then(|w| w.messages().iter().find(|m| m.id == msg))
                .and_then(|m| m.author.clone());
            crate::message_row::author_name(author.as_ref().and_then(|u| src.member(u)), &l)
        };
        let item = crate::media_viewer::ViewerItem {
            file,
            message: msg,
            sender,
            created: None,
        };
        let mut g = self.placed(crate::media_viewer::Gallery::new(vec![item], 0), cx);
        g.first_line = code.first_line;
        g.excerpt = true;
        self.session.update(cx, |s, cx| s.open_code(g, cx));
    }

    /// `g` with the conversation's name and the clock settings.
    fn placed(&self, g: crate::media_viewer::Gallery, cx: &App) -> crate::media_viewer::Gallery {
        let l = i18n::gpui::localizer(cx);
        let src = self.src(cx);
        let place = match (src.workspace_state(), src.conversation(&self.conversation)) {
            (Some(state), Some(c)) => Some(crate::media_viewer::place_label(
                &c.kind,
                &crate::sidebar::conversation_label(
                    state,
                    &crate::sidebar::MemberIndex::default(),
                    c,
                    &l,
                ),
            )),
            (None, Some(c)) if !c.name.is_empty() => {
                Some(crate::media_viewer::place_label(&c.kind, &c.name))
            }
            _ => None,
        };
        g.with_place(place).with_time(self.clock, self.tz.clone())
    }

    /// The card of snippet file `f`, from the cache or built once.
    fn snippet_card(&mut self, f: &FileRef, expanded: bool) -> Option<snippet::SnippetCard> {
        if f.tombstone || !files::previews_as_code(f) {
            return None;
        }
        let preview = f.preview.as_ref()?;
        let fresh = |e: &CachedSnippet| {
            Arc::ptr_eq(&e.preview, preview) && e.lines == f.lines && e.size == f.size
        };
        if !self.snippet_cards.get(&f.id).is_some_and(fresh) {
            if self.snippet_cards.len() >= SNIPPET_CACHE_MAX {
                self.snippet_cards.clear();
            }
            let files::Card::Snippet(card) = files::card_with(f, self.inline_images, false, false)
            else {
                return None;
            };
            self.snippet_card_builds += 1;
            self.snippet_cards.insert(
                f.id.clone(),
                CachedSnippet {
                    preview: preview.clone(),
                    lines: f.lines,
                    size: f.size,
                    card,
                },
            );
        }
        let mut card = self.snippet_cards.get(&f.id)?.card.clone();
        card.expanded = expanded;
        Some(card)
    }

    /// Snippet cards built so far; a repaint of unchanged snippets adds none.
    #[doc(hidden)]
    pub fn snippet_card_builds(&self) -> usize {
        self.snippet_card_builds
    }

    /// The pills moving right now, as `(message, shortcode)` (for tests).
    #[doc(hidden)]
    pub fn animating_reactions(&self, cx: &App) -> Vec<(MessageId, String)> {
        self.reaction_motion
            .animating(cx.background_executor().now())
    }

    /// Times the window was mirrored into the list; a session notification
    /// that left the window alone adds none.
    #[doc(hidden)]
    pub fn sync_passes(&self) -> usize {
        self.sync_passes
    }

    /// The session for a read while drawing. A source that reports
    /// [`TimelineSource::shown_rev`] is read untracked: the cached view is not
    /// invalidated by every session notification, and the observer in
    /// [`Self::new`] draws again when the revision, the window or the older
    /// pages change. A source without a revision stays a tracked read.
    fn src<'a>(&self, cx: &'a App) -> &'a S {
        let s = self.session.read_untracked(cx);
        if s.shown_rev().is_some() {
            s
        } else {
            self.session.read(cx)
        }
    }

    /// Times the timeline was drawn; a notification that changed nothing it
    /// shows adds none.
    #[doc(hidden)]
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// Rows marked for a new measure so far; moving the selection adds none
    /// (a highlight does not change a height).
    #[doc(hidden)]
    pub fn remeasured_rows(&self) -> usize {
        self.remeasured_rows.get()
    }

    /// Copies the source's collapsed flag; a flip drops the reveals made under
    /// the old one and lays the rows out again.
    fn sync_collapsed(&mut self, cx: &mut Context<Self>) {
        let now = self
            .session
            .read(cx)
            .previews_collapsed(&self.conversation, cx);
        if now == self.collapsed {
            return;
        }
        self.collapsed = now;
        self.previews_revealed.clear();
        if now {
            self.revealed.clear();
        }
        self.remeasure_all();
        cx.notify();
    }

    /// How images preview now: a collapsed conversation always asks for a click.
    fn effective_inline(&self) -> InlineImages {
        if self.collapsed {
            InlineImages::OnClick
        } else {
            self.inline_images
        }
    }

    /// Whether the conversation's previews are collapsed.
    #[doc(hidden)]
    pub fn previews_collapsed(&self) -> bool {
        self.collapsed
    }

    /// Marks every row for a new measure (a height may have changed).
    fn remeasure_all(&self) {
        self.remeasured_rows
            .set(self.remeasured_rows.get() + self.list.item_count());
        self.list.remeasure();
    }

    /// Times the loaded authors were searched for the next status expiry.
    #[doc(hidden)]
    pub fn status_scans(&self) -> usize {
        self.status_scans
    }

    /// Snippet cards held in the cache.
    #[doc(hidden)]
    pub fn snippet_cache_len(&self) -> usize {
        self.snippet_cards.len()
    }

    /// Shows the snippet `id` in full, or cuts it back to its first lines.
    pub fn toggle_snippet(&mut self, id: FileId, cx: &mut Context<Self>) {
        if !self.snippets_expanded.remove(&id) {
            self.snippets_expanded.insert(id);
        }
        self.remeasure_all();
        cx.notify();
    }

    pub fn set_clock(&mut self, clock: Clock, cx: &mut Context<Self>) {
        self.clock = clock;
        self.remeasure_all();
        cx.notify();
    }

    pub fn set_conversation(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if c == self.conversation {
            return;
        }
        self.conversation = c;
        self.previews_revealed.clear();
        self.folded.clear();
        self.strips.clear();
        self.collapsed = self
            .session
            .read(cx)
            .previews_collapsed(&self.conversation, cx);
        self.selected = None;
        self.drop_pending_delete(cx);
        self.requested_older = None;
        self.ids.clear();
        self.keys.clear();
        self.layout.clear();
        self.top = TopEdge::Loading;
        self.open_marker = None;
        self.forget_motions();
        self.list.reset(0);
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.follow_mode = gpui::FollowMode::Tail;
        self.menu = None;
        self.picker = None;
        self.picker_target = None;
        self.upload_notice = None;
        self.hovered = None;
        self.reveal = None;
        self.highlighted = None;
        self.highlight_timer = None;
        self.status_wake = None;
        self.status_seen = None;
        self.sync(cx);
        self.arm_status_wake(cx);
        self.apply_jump(cx);
        self.schedule_focus_report(cx);
        cx.notify();
    }

    /// The code font family, clock, and avatar switch the rows render with (test hooks).
    pub fn code_font(&self) -> &SharedString {
        &self.code_font
    }
    pub fn clock(&self) -> Clock {
        self.clock
    }
    pub fn inline_images(&self) -> InlineImages {
        self.inline_images
    }
    pub fn shows_avatars(&self) -> bool {
        self.show_avatars
    }

    /// The row density the list is laid out for (a test hook).
    pub fn density(&self) -> settings::Density {
        self.density
    }

    /// The dividers above each row (a test hook).
    pub fn leads(&self) -> Vec<Lead> {
        self.layout.iter().map(|r| r.lead).collect()
    }

    /// Whether each row renders grouped under the one above (a test hook).
    pub fn grouped(&self) -> Vec<bool> {
        self.layout.iter().map(|r| r.grouped).collect()
    }

    /// Number of rows built by the virtualised list since the last render.
    pub fn rendered_rows(&self) -> usize {
        self.rendered
    }

    /// True while the view is pinned to the newest message.
    pub fn is_at_bottom(&self) -> bool {
        self.list.is_following_tail()
    }

    pub fn pending_delete(&self) -> Option<&MessageId> {
        self.pending_delete.as_ref()
    }

    /// The message `id` as the delete confirmation previews it (board
    /// MessageStates): author, time, picture, text and its channel.
    pub fn message_preview(
        &self,
        id: &MessageId,
        l: &i18n::Localizer,
        cx: &App,
    ) -> Option<crate::channel_admin::DeletePreview> {
        let s = self.src(cx);
        let m = s
            .window(&id.conversation)?
            .messages()
            .iter()
            .find(|m| &m.id == id)?;
        let member = m.author.as_ref().and_then(|u| s.member(u));
        let channel = s.conversation(&id.conversation).and_then(|c| match c.kind {
            domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
                Some(gpui::SharedString::from(format!("#{}", c.name)))
            }
            _ => None,
        });
        Some(crate::channel_admin::DeletePreview {
            author: author_name(member, l),
            time: format_time(&m.id.ts, self.clock, &self.tz, l).into(),
            avatar: member.and_then(|mem| {
                mem.avatar_for(themes::metrics::LAYOUT_AVATAR_MD.as_f32())
                    .cloned()
            }),
            text: self.delete_preview(m, cx).into(),
            channel,
        })
    }

    /// Summary row data for a thread root; `None` without the threads capability or replies.
    pub fn thread_summary(&self, id: &MessageId, cx: &App) -> Option<ThreadSummary> {
        let s = self.src(cx);
        if !s.capabilities().threads {
            return None;
        }
        let m = s
            .window(&self.conversation)?
            .messages()
            .iter()
            .find(|m| &m.id == id)?;
        self.thread_summary_of(m, cx)
    }

    /// [`Self::thread_summary`] for a message the caller already holds.
    fn thread_summary_of(&self, m: &domain::Message, cx: &App) -> Option<ThreadSummary> {
        let s = self.src(cx);
        if !s.capabilities().threads {
            return None;
        }
        let l = cx.localizer();
        let authors = authors_of(m, |u| s.member(u), l);
        summary_for(m, authors, crate::now_secs(cx), l)
    }

    /// The muted line above a thread reply that was also sent to the channel
    /// ("Replied to a thread: <root snippet>"); `None` for any other message.
    /// Built fresh (nothing is kept): render reads the kept line.
    pub fn broadcast_context(&self, id: &MessageId, cx: &App) -> Option<String> {
        let s = self.src(cx);
        let w = s.window(&self.conversation)?;
        let m = w.messages().iter().find(|m| &m.id == id)?;
        BroadcastCache::new()
            .get_or_build(
                &self.conversation,
                m,
                w.revision(),
                cx.localizer(),
                || w.messages(),
                |r| root_snippet(s, r),
            )
            .map(|line| line.label.to_string())
    }

    /// Asks the host to open the thread panel for `root`.
    pub fn open_thread(&mut self, root: MessageId, cx: &mut Context<Self>) {
        if self.src(cx).capabilities().threads {
            cx.emit(TimelineEvent::OpenThread(root));
        }
    }

    fn open_thread_action(&mut self, _: &OpenThread, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.open_thread(id, cx);
        }
    }

    pub fn picker(&self) -> Option<&Entity<EmojiPicker>> {
        self.picker.as_ref()
    }

    /// Pills of message `id`, in provider order.
    pub fn reaction_pills(&self, id: &MessageId, cx: &App) -> Vec<Pill> {
        let s = self.src(cx);
        let Some(m) = s
            .window(&self.conversation)
            .and_then(|w| w.messages().iter().find(|m| &m.id == id))
        else {
            return Vec::new();
        };
        self.reaction_pills_of(m, cx)
    }

    /// [`Self::reaction_pills`] for a message the caller already holds.
    fn reaction_pills_of(&self, m: &domain::Message, cx: &App) -> Vec<Pill> {
        let s = self.src(cx);
        crate::reactions::pills_of(m, |c| s.custom_emoji_image(c))
    }

    /// Tooltip text of the pill `shortcode` of message `id`, as the tooltip
    /// shows it when it opens.
    pub fn reaction_tooltip(&self, id: &MessageId, shortcode: &str, cx: &App) -> String {
        self.reaction_pills(id, cx)
            .iter()
            .find(|p| &*p.emoji.shortcode == shortcode)
            .map(|p| self.reaction_names(&p.users, cx))
            .unwrap_or_default()
    }

    /// Tooltip text of a pill, built when its tooltip opens.
    fn reaction_names(&self, users: &[domain::UserId], cx: &App) -> String {
        let s = self.src(cx);
        crate::reactions::tooltip_for(users, |u| s.member(u), cx.localizer())
    }

    /// Toggles the current user's reaction (what a pill click does).
    pub fn toggle_reaction(&mut self, id: MessageId, emoji: EmojiRef, cx: &mut Context<Self>) {
        let me = self
            .reaction_pills(&id, cx)
            .iter()
            .any(|p| p.emoji.shortcode == emoji.shortcode && p.me);
        self.session.update(cx, |s, cx| s.react(id, emoji, !me, cx));
    }

    /// Opens the emoji picker for message `id`.
    pub fn open_picker(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let (custom, enabled, recent) = {
            let s = self.src(cx);
            (
                s.custom_emoji(),
                s.capabilities().custom_emoji,
                s.recent_emoji(),
            )
        };
        let picker = cx.new(|cx| {
            let mut p = EmojiPicker::new(custom, enabled, cx);
            p.set_recent(recent, cx);
            p
        });
        // The keyboard goes back to the timeline when the picker closes, or it
        // would be lost with the picker.
        cx.subscribe_in(&picker, window, |this, _, ev: &EmojiPicked, window, cx| {
            if let Some(id) = this.picker_target.take() {
                this.picker = None;
                this.toggle_reaction_to(id, ev.0.clone(), true, cx);
            }
            window.focus(&this.focus, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            &picker,
            window,
            |this, _, _: &PickerDismissed, window, cx| {
                this.picker = None;
                this.picker_target = None;
                window.focus(&this.focus, cx);
                cx.notify();
            },
        )
        .detach();
        window.focus(&picker.focus_handle(cx), cx);
        self.picker = Some(picker);
        self.picker_target = Some(id);
        cx.notify();
    }

    fn toggle_reaction_to(
        &mut self,
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
        cx: &mut Context<Self>,
    ) {
        self.session.update(cx, |s, cx| s.react(id, emoji, add, cx));
    }

    fn add_reaction(&mut self, _: &AddReaction, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.open_picker(id, window, cx);
        }
    }

    pub fn select(&mut self, id: Option<MessageId>, cx: &mut Context<Self>) {
        if self.selected != id {
            self.drop_pending_delete(cx);
        }
        // Selection only paints the row's highlight: no height changes, so
        // no row is measured again.
        self.selected = id;
        cx.notify();
    }

    /// Runs the delete of the message waiting for an answer.
    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.pending_delete.take() {
            match self.pending_delete_file.take() {
                Some(file) => self.session.update(cx, |s, cx| s.delete_file(file, cx)),
                None => self.session.update(cx, |s, cx| s.delete(id, cx)),
            }
            cx.notify();
        }
    }

    /// Keeps the message that was waiting for a delete answer.
    pub fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_delete_file = None;
        if self.pending_delete.take().is_some() {
            cx.notify();
        }
    }

    /// Forgets the pending delete and tells the host to close its dialog.
    fn drop_pending_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_delete_file = None;
        if self.pending_delete.take().is_some() {
            cx.emit(TimelineEvent::DeleteCancelled);
        }
    }

    /// The preview of `m` for the delete dialog: plain text, one line.
    fn delete_preview(&self, m: &Message, cx: &App) -> String {
        let s = self.src(cx);
        let none = domain::UserGroups::default();
        let groups = s.workspace_state().map_or(&none, |w| &w.user_groups);
        crate::message_row::preview_text(s.content().as_ref(), m, groups)
    }

    fn selected_own(&self, cx: &App) -> Option<Message> {
        let id = self.selected.as_ref()?;
        let s = self.src(cx);
        let m = s
            .window(&self.conversation)?
            .messages()
            .iter()
            .find(|m| &m.id == id)?;
        is_own(m, s.self_user()).then(|| m.clone())
    }

    /// `timeline::OpenActions` (Enter): the selected message's actions menu,
    /// the keyboard's way to everything the hover bar offers.
    fn open_actions(&mut self, _: &OpenActions, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.open_menu(id, cx);
            cx.notify();
        }
    }

    fn edit_message(&mut self, _: &EditMessage, _: &mut Window, cx: &mut Context<Self>) {
        if !self.src(cx).capabilities().edit {
            return;
        }
        if let Some(m) = self.selected_own(cx) {
            cx.emit(TimelineEvent::EditRequested {
                id: m.id,
                text: m.text.to_string(),
            });
        }
    }

    fn delete_message(&mut self, _: &DeleteMessage, _: &mut Window, cx: &mut Context<Self>) {
        if !self.src(cx).capabilities().delete {
            return;
        }
        // One delete question at a time: the open dialog answers the pending one.
        if self.pending_delete.is_some() {
            return;
        }
        if let Some(m) = self.selected_own(cx) {
            let id = m.id.clone();
            self.pending_delete = Some(id.clone());
            self.pending_delete_file = None;
            let text = self.delete_preview(&m, cx);
            cx.emit(TimelineEvent::DeleteRequested { id, text });
            cx.notify();
        }
    }

    fn find(&self, id: &MessageId, cx: &App) -> Option<Message> {
        self.src(cx)
            .window(&self.conversation)?
            .messages()
            .iter()
            .find(|m| &m.id == id)
            .cloned()
    }

    /// The actions the menu of message `id` offers (see [`actions_for`]).
    pub fn actions(&self, id: &MessageId, cx: &App) -> Vec<MessageAction> {
        let s = self.src(cx);
        let Some(m) = self.find(id, cx) else {
            return Vec::new();
        };
        let mut out = actions_for(
            &m,
            s.capabilities(),
            is_own(&m, s.self_user()),
            s.web_url(id).is_some(),
        );
        if s.can_remind() && !out.is_empty() {
            // After Save for later, as in the board's menu.
            let at = out
                .iter()
                .position(|a| matches!(a, MessageAction::Save | MessageAction::RemoveSaved))
                .or_else(|| out.iter().position(|a| *a == MessageAction::AddReaction))
                .map_or(0, |i| i + 1);
            out.insert(at, MessageAction::RemindMe);
        }
        if !out.is_empty() {
            // The plugins' group, before Edit and Delete (board GithubPreview).
            let mut at = out
                .iter()
                .position(|a| {
                    matches!(
                        a,
                        MessageAction::Edit | MessageAction::DeleteFile(_) | MessageAction::Delete
                    )
                })
                .unwrap_or(out.len());
            if s.preview_offer(&m, cx).is_some() {
                out.insert(at, MessageAction::PreviewLinks);
                at += 1;
            }
            if s.issue_offer(&m, cx).is_some() {
                out.insert(at, MessageAction::CreateIssue);
                at += 1;
            }
            let plugin = s.plugin_actions(&m, cx).len();
            for ix in 0..plugin.min(crate::message_actions::MAX_PLUGIN_ACTIONS) {
                out.insert(at, MessageAction::Plugin(ix as u8));
                at += 1;
            }
            let shortcuts = s.message_shortcuts(&m, cx).len();
            for ix in 0..shortcuts.min(crate::message_actions::MAX_APP_SHORTCUTS) {
                out.insert(at, MessageAction::AppShortcut(ix as u8));
                at += 1;
            }
        }
        out
    }

    /// The message whose "Remind me" presets are open.
    pub fn remind_menu(&self) -> Option<&MessageId> {
        self.remind_menu.as_ref()
    }

    /// The first "Remind me" preset's focus.
    pub fn remind_focus(&self) -> &FocusHandle {
        &self.remind_first
    }

    /// The zone the "Remind me" presets are read and labelled in.
    fn remind_zone(&self, cx: &App) -> TimeZone {
        self.src(cx)
            .reminder_zone(cx)
            .unwrap_or_else(|| self.tz.clone())
    }

    /// Closes the "Remind me" presets, the focus back on the timeline.
    pub fn close_remind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remind_menu.take().is_some() {
            self.remeasure_all();
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Adds a reminder about message `id` at `preset` and closes the presets.
    pub fn remind(&mut self, id: MessageId, preset: domain::RemindPreset, cx: &mut Context<Self>) {
        self.remind_menu = None;
        self.remeasure_all();
        let now = crate::now(cx).to_zoned_datetime(self.remind_zone(cx));
        if let Some(at) = preset.at(&now) {
            self.session.update(cx, |s, cx| s.remind_about(id, at, cx));
        }
        cx.notify();
    }

    /// Opens the actions menu of message `id` (the hover button and the
    /// right click do the same). The row keeps its hover bar while the menu
    /// is open, so the pointer can travel from one to the other.
    pub fn open_menu(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.menu = Some(id.clone());
        self.menu_at = None;
        self.hovered = Some(id.clone());
        self.select(Some(id), cx);
    }

    /// Puts the pointer on message `id`, for a host with no pointer (the
    /// visual baselines).
    pub fn hover(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.hovered = Some(id);
        cx.notify();
    }

    /// The message whose actions menu is open, if one is.
    pub fn menu_open_for(&self) -> Option<&MessageId> {
        self.menu.as_ref()
    }

    /// Closes the actions menu, the focus back on the timeline.
    pub fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Opens the date menu of the divider above message `ts`, or closes it
    /// when it is that divider's menu already. The calendar starts on the
    /// divider's month.
    fn toggle_date_menu(&mut self, ts: MessageTs, window: &mut Window, cx: &mut Context<Self>) {
        if self.date_menu_just_closed.take(&ts) {
            return;
        }
        if self.date_menu.as_ref().is_some_and(|m| m.ix_ts == ts) {
            self.close_date_menu(window, cx);
            return;
        }
        if self.open_date_menu(ts, cx) {
            // The keyboard lands on the first quick date (Tab then walks the
            // menu); Escape reaches the timeline from there.
            window.focus(&self.date_first, cx);
        }
    }

    /// Opens the date menu of the divider above message `ts` on that day's
    /// month. False when the timestamp has no readable day.
    pub fn open_date_menu(&mut self, ts: MessageTs, cx: &mut Context<Self>) -> bool {
        let day =
            ts.0.split('.')
                .next()
                .and_then(|s| s.parse::<i64>().ok())
                .and_then(|s| timeline_dividers::local_day(s, &self.tz))
                .or_else(|| timeline_dividers::local_day(crate::now_secs(cx), &self.tz));
        let Some(day) = day else {
            return false;
        };
        self.menu = None;
        self.date_menu = Some(DateMenu {
            ix_ts: ts,
            view: (day.year(), day.month()),
        });
        cx.notify();
        true
    }

    /// Closes the date menu, the focus back on the timeline.
    pub fn close_date_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.date_menu.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The timestamp of the divider whose date menu is open.
    pub fn date_menu_ts(&self) -> Option<&MessageTs> {
        self.date_menu.as_ref().map(|m| &m.ix_ts)
    }

    /// The date menu's first quick date's focus.
    pub fn date_menu_focus(&self) -> &FocusHandle {
        &self.date_first
    }

    /// The `(year, month)` the open date menu's calendar shows.
    pub fn date_menu_view(&self) -> Option<(i16, i8)> {
        self.date_menu.as_ref().map(|m| m.view)
    }

    fn shift_date_month(&mut self, delta: i8, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.date_menu {
            m.view = crate::datetime_picker::shift_month(m.view.0, m.view.1, delta);
            cx.notify();
        }
    }

    /// Jumps to the start of local day `date` and closes the date menu.
    /// A day after today does nothing; returns whether it jumped.
    fn jump_date(&mut self, date: jiff::civil::Date, cx: &mut Context<Self>) -> bool {
        let today = timeline_dividers::local_day(crate::now_secs(cx), &self.tz);
        if today.is_some_and(|t| date > t) {
            return false;
        }
        let Some(at) = timeline_dividers::start_of_day_ts(date, &self.tz) else {
            return false;
        };
        self.date_menu = None;
        // The focus the menu held goes back to the timeline on the next render.
        self.refocus = true;
        cx.notify();
        let c = self.conversation.clone();
        self.session.update(cx, |s, cx| s.jump_to_date(c, at, cx));
        true
    }

    /// Runs a menu action on message `id` and closes the menu. An action the
    /// message does not offer does nothing.
    pub fn run_action(
        &mut self,
        action: MessageAction,
        id: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if !self.actions(&id, cx).contains(&action) {
            cx.notify();
            return;
        }
        match action {
            MessageAction::ReplyInThread => self.open_thread(id, cx),
            MessageAction::AddReaction => self.open_picker(id, window, cx),
            MessageAction::Save | MessageAction::RemoveSaved => {
                self.set_saved(id, action == MessageAction::Save, cx)
            }
            MessageAction::Pin | MessageAction::Unpin => {
                self.set_pinned(id, action == MessageAction::Pin, cx)
            }
            MessageAction::CopyLink => {
                self.copy_link(&id, cx);
            }
            // Opens the presets with the first one focused; again, closes them.
            MessageAction::RemindMe if self.remind_menu.as_ref() == Some(&id) => {
                self.close_remind(window, cx);
            }
            MessageAction::RemindMe => {
                self.remind_menu = Some(id);
                self.remeasure_all();
                window.focus(&self.remind_first, cx);
            }
            MessageAction::Forward => cx.emit(TimelineEvent::ForwardRequested { id }),
            MessageAction::MarkUnread => self.mark_unread(id, cx),
            MessageAction::OpenInNewWindow => cx.emit(TimelineEvent::OpenInNewWindow(id)),
            MessageAction::PreviewLinks => {
                if let Some(m) = self.find(&id, cx) {
                    self.session.update(cx, |s, cx| s.preview_links(&m, cx));
                }
            }
            MessageAction::CreateIssue => {
                if let Some(m) = self.find(&id, cx) {
                    self.session.update(cx, |s, cx| s.create_issue(&m, cx));
                }
            }
            MessageAction::Plugin(ix) => {
                if let Some(m) = self.find(&id, cx) {
                    self.session
                        .update(cx, |s, cx| s.run_plugin_action(&m, usize::from(ix), cx));
                }
            }
            MessageAction::AppShortcut(ix) => {
                if let Some(m) = self.find(&id, cx) {
                    self.session.update(cx, |s, cx| {
                        let shortcut = s.message_shortcuts(&m, cx).into_iter().nth(usize::from(ix));
                        if let Some(shortcut) = shortcut {
                            s.interact(
                                domain::Input::RunShortcut {
                                    shortcut: shortcut.into(),
                                    conversation: m.id.conversation.clone(),
                                    message: Some(m.id.clone()),
                                },
                                cx,
                            );
                        }
                    });
                }
            }
            MessageAction::Edit => {
                if let Some(m) = self.find(&id, cx) {
                    cx.emit(TimelineEvent::EditRequested {
                        id: m.id,
                        text: m.text.to_string(),
                    });
                }
            }
            MessageAction::Delete | MessageAction::DeleteFile(_)
                if self.pending_delete.is_some() => {}
            MessageAction::Delete => {
                if let Some(m) = self.find(&id, cx) {
                    self.pending_delete = Some(id.clone());
                    self.pending_delete_file = None;
                    let text = self.delete_preview(&m, cx);
                    cx.emit(TimelineEvent::DeleteRequested { id, text });
                }
            }
            MessageAction::DeleteFile(ix) => {
                let file = self
                    .find(&id, cx)
                    .and_then(|m| m.files.get(usize::from(ix)).cloned());
                if let Some(f) = file {
                    let name = f.title.as_deref().unwrap_or(&f.name).to_owned();
                    self.pending_delete = Some(id.clone());
                    self.pending_delete_file = Some(f.id.clone());
                    cx.emit(TimelineEvent::DeleteFileRequested {
                        id,
                        file: f.id,
                        name,
                    });
                }
            }
        }
        cx.notify();
    }

    /// Pins or unpins message `id`.
    pub fn set_pinned(&mut self, id: MessageId, pinned: bool, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.set_pinned(id, pinned, cx));
    }

    /// Saves message `id` for later or removes it from the saved items.
    pub fn set_saved(&mut self, id: MessageId, saved: bool, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| s.set_saved(id, saved, cx));
    }

    /// Puts the provider's link to message `id` on the clipboard; false when
    /// the provider has none.
    pub fn copy_link(&mut self, id: &MessageId, cx: &mut Context<Self>) -> bool {
        match self.src(cx).web_url(id) {
            Some(url) => {
                crate::toast_stack::Toasts::copy_link(url, cx);
                true
            }
            None => false,
        }
    }

    fn toggle_pin_action(&mut self, _: &TogglePin, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if let Some(m) = self.find(&id, cx) {
            let a = if m.pinned {
                MessageAction::Unpin
            } else {
                MessageAction::Pin
            };
            self.run_action(a, id, window, cx);
        }
    }

    fn toggle_saved_action(
        &mut self,
        _: &ToggleSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if let Some(m) = self.find(&id, cx) {
            let a = if m.saved {
                MessageAction::RemoveSaved
            } else {
                MessageAction::Save
            };
            self.run_action(a, id, window, cx);
        }
    }

    fn copy_link_action(&mut self, _: &CopyLink, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.run_action(MessageAction::CopyLink, id, window, cx);
        }
    }

    fn maybe_load_older(&mut self, cx: &mut Context<Self>) {
        let Some(oldest) = self.ids.first().cloned() else {
            return;
        };
        if self.requested_older.as_ref() == Some(&oldest) {
            return;
        }
        let more = self
            .src(cx)
            .window(&self.conversation)
            .is_some_and(|w| w.has_more_before());
        if !more {
            return;
        }
        self.requested_older = Some(oldest);
        self.older_retry = false;
        let c = self.conversation.clone();
        self.session.update(cx, |s, cx| s.load_older(c, cx));
    }

    /// Mirrors the source's window into the list, keeping the scroll position
    /// when older pages are prepended or newer messages appended.
    fn sync(&mut self, cx: &mut Context<Self>) {
        // A detached window must not stick to its bottom: it is a place in
        // history, not the live tail.
        let mode = if self.is_detached(cx) {
            gpui::FollowMode::Normal
        } else {
            gpui::FollowMode::Tail
        };
        if self.follow_mode != mode {
            self.follow_mode = mode;
            self.list.set_follow_mode(mode);
        }
        // Most session notifications leave the window alone: nothing to
        // mirror then, unless midnight passed and the day labels moved.
        let seen = {
            let w = self.src(cx).window(&self.conversation);
            (
                w.map(MessageWindow::revision),
                w.is_some_and(|w| w.has_more_before()),
            )
        };
        let day_rolled =
            self.leads_day != timeline_dividers::local_day(crate::now_secs(cx), &self.tz);
        if !day_rolled
            && self
                .synced
                .as_ref()
                .is_some_and(|(c, rev, more)| *c == self.conversation && (*rev, *more) == seen)
        {
            return;
        }
        self.synced = Some((self.conversation.clone(), seen.0, seen.1));
        self.sync_passes += 1;
        let (new, new_keys, sig) = {
            let session = self.src(cx);
            match session.window(&self.conversation) {
                Some(w) => (
                    w.messages().iter().map(|m| m.id.clone()).collect(),
                    w.messages().iter().map(row_key).collect(),
                    window_signature(w.messages()),
                ),
                None => (Vec::new(), Vec::new(), 0),
            }
        };
        let old = std::mem::replace(&mut self.ids, new);
        let old_keys = std::mem::replace(&mut self.keys, new_keys);
        if !self.previews.is_empty() && old != self.ids {
            // Preview state of messages that left the window goes with them.
            let loaded: HashSet<&MessageId> = self.ids.iter().collect();
            self.previews.retain(|id, _| loaded.contains(id));
        }
        let loaded = self.observe_reactions(&old, cx);
        self.follow_confirmed(&old, &old_keys);
        let entered = self.start_motions(&old_keys, loaded, cx);
        if old != self.ids {
            self.drop_gone(cx);
        }
        let marker_was_none = self.open_marker.is_none();
        let remeasure = match id_splices(&old_keys, &self.keys) {
            IdOps::Same => sig != self.sig,
            IdOps::Reset => {
                self.list.reset(self.ids.len());
                false
            }
            IdOps::Splice(ops) => {
                for (range, count) in ops {
                    self.list.splice(range, count);
                }
                true
            }
        };
        self.sig = sig;
        self.capture_marker(cx);
        let marker_new = marker_was_none && self.open_marker.is_some();
        // Once per window change (the gate above), never per frame. The start
        // of history shows or hides the intro above the first row.
        let divider = self.new_divider_at();
        let flipped = self.recompute_layout(cx);
        if entered && divider.is_none() {
            self.start_divider(cx);
        }
        // Rows are laid out again only when the window changed or something a
        // row shows did (an edit, a reaction, a delivery state), not on every
        // session notify.
        if remeasure || marker_new || day_rolled || flipped {
            self.remeasure_all();
        }
    }

    /// Starts what the change of the window from `old` asks for: a new row at
    /// the bottom that you sent or that just arrived, a send confirmed or
    /// failed, and the pill when the window left the live tail. Whether a row
    /// entered. The first sight of a window (a channel switch, or one loaded
    /// again) starts nothing, and `loaded` rows never move.
    fn start_motions(&mut self, old: &[RowKey], loaded: bool, cx: &mut Context<Self>) -> bool {
        // Read before the list is spliced: where the reader was.
        let at_bottom = self.list.is_following_tail();
        let session = self.session.read(cx);
        let Some(w) = session.window(&self.conversation) else {
            // Dropped (to the newest messages, lean mode): what loads next is
            // not new.
            self.forget_motions();
            return false;
        };
        let (shown, detached, offline) = (self.shown, w.has_more_after(), session.offline());
        self.shown |= w.is_loaded();
        self.motion.prune(cx);
        let was_pending = std::mem::take(&mut self.pending);
        let old: HashSet<&RowKey> = old.iter().collect();
        // Rows after the last one known were appended; a window with nothing
        // in common was replaced.
        let appended = match self.keys.iter().rposition(|k| old.contains(k)) {
            Some(last) => last + 1,
            None if old.is_empty() => 0,
            None => self.keys.len(),
        };
        let mut entered = false;
        for (ix, (m, key)) in w.messages().iter().zip(&self.keys).enumerate() {
            if m.state == DeliveryState::Pending {
                self.pending.insert(key.clone(), !offline);
            }
            if !shown || loaded {
                continue;
            }
            if let Some(dimmed) = was_pending.get(key) {
                match m.state {
                    DeliveryState::Delivered if *dimmed => {
                        self.motion.start(key, RowPart::Confirm, cx)
                    }
                    DeliveryState::Failed(_) => self.motion.start(key, RowPart::Failed, cx),
                    _ => {}
                }
            } else if ix >= appended && !old.contains(key) {
                let yours =
                    m.state == DeliveryState::Pending && m.author.as_ref() == session.self_user();
                if yours || (at_bottom && !detached && session.arrived_live(&m.id)) {
                    self.motion.start(key, RowPart::Enter, cx);
                    entered = true;
                }
            }
        }
        if w.is_loaded() {
            if !detached {
                self.pill = None;
            } else if self.detached_seen == Some(false) && !crate::motion::still(cx) {
                self.pill = Some(Run::new(themes::metrics::DURATION_BASE, cx));
            }
            self.detached_seen = Some(detached);
        }
        entered
    }

    /// No window is shown: nothing moves, and the next one is seen first.
    fn forget_motions(&mut self) {
        self.motion.clear();
        self.pill = None;
        self.pending.clear();
        self.shown = false;
        self.detached_seen = None;
    }

    /// The row the "New" divider sits above.
    fn new_divider_at(&self) -> Option<usize> {
        self.layout.iter().position(|r| r.lead.new)
    }

    fn start_divider(&mut self, cx: &App) {
        if let Some(key) = self.new_divider_at().and_then(|ix| self.keys.get(ix)) {
            self.motion.start(key, RowPart::Divider, cx);
        }
    }

    /// Rows and the pill in motion (test hook).
    pub fn motions(&self) -> usize {
        self.motion.len() + usize::from(self.pill.is_some())
    }

    /// The progress last drawn of `part` on the row of `id` (test hook).
    pub fn motion_progress(&self, id: &MessageId, part: RowPart) -> Option<f32> {
        let key = self.keys.get(self.ids.iter().position(|i| i == id)?)?;
        self.motion.run(key, part).map(Run::drawn)
    }

    /// The progress last drawn of the pill's slide (test hook).
    pub fn pill_progress(&self) -> Option<f32> {
        self.pill.as_ref().map(Run::drawn)
    }

    fn render_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.keys.get(ix) {
            Some(key) if self.motion.running(key, cx) => {
                let key = key.clone();
                self.moving_row(ix, &key, window, cx)
            }
            _ => self.render_row(ix, window, cx),
        }
    }

    /// One frame of a row in motion.
    fn moving_row(
        &mut self,
        ix: usize,
        key: &RowKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut sample = |part| self.motion.run(key, part).map(|r| r.sample(window, cx));
        let enter = sample(RowPart::Enter).unwrap_or(1.0);
        let confirm = sample(RowPart::Confirm).unwrap_or(1.0);
        let dimmed = crate::message_row::PENDING_OPACITY;
        let row = self.render_row(ix, window, cx);
        let row = div()
            .w_full()
            .debug_selector(|| "timeline-motion-row".into())
            .opacity(enter * (dimmed + (1.0 - dimmed) * confirm))
            .child(row);
        // The slot stays where the list laid it out; only the paint is lower.
        div()
            .w_full()
            .debug_selector(|| "timeline-motion-slot".into())
            .child(Offset::new(themes::metrics::SPACE_2 * (1.0 - enter), row))
            .into_any_element()
    }

    /// The pill, sliding up while its run lasts.
    fn pill_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.pill {
            Some(run) if !run.done(cx) => {
                let t = run.sample(window, cx);
                let pill = div().opacity(t).child(self.jump_pill(cx));
                Offset::new(themes::metrics::SPACE_4 * (1.0 - t), pill).into_any_element()
            }
            _ => {
                self.pill = None;
                self.jump_pill(cx)
            }
        }
    }

    /// The bar that leads back to the newest messages.
    fn jump_pill(&self, cx: &mut Context<Self>) -> AnyElement {
        let l = i18n::gpui::localizer(cx);
        let text = t!(l, "timeline-jump-to-latest").into_owned();
        let colors = *cx.theme().colors();
        div()
            .id("timeline-jump-to-latest")
            .debug_selector(|| "timeline-jump-to-latest".into())
            .flex_none()
            .px_3()
            .py_1()
            .text_xs()
            .cursor_pointer()
            .bg(colors.element_selected)
            .text_color(colors.text)
            .child(text)
            .on_click(cx.listener(|this, _, _, cx| this.jump_to_latest(cx)))
            .into_any_element()
    }

    /// Starts the pill animations for what changed since `old`, the ids shown
    /// before. Whether a load changed the window since the last sync.
    fn observe_reactions(&mut self, old: &[MessageId], cx: &App) -> bool {
        let loads = self
            .src(cx)
            .window(&self.conversation)
            .map_or(0, MessageWindow::loads);
        let loaded = std::mem::replace(&mut self.loads, loads) != loads;
        let messages = self
            .src(cx)
            .window(&self.conversation)
            .map_or(&[][..], |w| w.messages());
        self.reaction_motion.observe(
            messages.iter(),
            |id| old.contains(id),
            old != self.ids.as_slice(),
            cx.background_executor().now(),
            loaded || crate::motion::still(cx),
        );
        loaded
    }

    /// A message the server confirmed has a new id (its ts): the per-message
    /// state that names it (selection, open menus, hover) moves to it.
    fn follow_confirmed(&mut self, old: &[MessageId], old_keys: &[RowKey]) {
        if old == self.ids.as_slice() {
            return;
        }
        let by_key: HashMap<&RowKey, &MessageId> = old_keys.iter().zip(old).collect();
        let moved: HashMap<MessageId, MessageId> = self
            .keys
            .iter()
            .zip(&self.ids)
            .filter_map(|(k, n)| {
                by_key
                    .get(k)
                    .filter(|o| **o != n)
                    .map(|o| ((*o).clone(), n.clone()))
            })
            .collect();
        if moved.is_empty() {
            return;
        }
        for slot in [
            &mut self.selected,
            &mut self.pending_delete,
            &mut self.menu,
            &mut self.remind_menu,
            &mut self.hovered,
            &mut self.highlighted,
            &mut self.picker_target,
        ] {
            if let Some(n) = slot.as_ref().and_then(|i| moved.get(i)) {
                *slot = Some(n.clone());
            }
        }
    }

    /// Per-message state (selection, hover, open menus, the delete question,
    /// the emoji picker) of a message that left the window goes with it. The
    /// host closes its delete dialog, and the focus a closed menu or picker
    /// held returns to the timeline on the next render.
    fn drop_gone(&mut self, cx: &mut Context<Self>) {
        let ids = &self.ids;
        let gone = |slot: &Option<MessageId>| slot.as_ref().is_some_and(|id| !ids.contains(id));
        let pending = gone(&self.pending_delete);
        let picker = gone(&self.picker_target);
        let mut refocus = picker;
        for slot in [&mut self.menu, &mut self.remind_menu] {
            if gone(slot) {
                *slot = None;
                refocus = true;
            }
        }
        for slot in [&mut self.selected, &mut self.hovered] {
            if gone(slot) {
                *slot = None;
            }
        }
        if self
            .date_menu
            .as_ref()
            .is_some_and(|d| !self.ids.iter().any(|i| i.ts == d.ix_ts))
        {
            self.date_menu = None;
            refocus = true;
        }
        if picker {
            self.picker = None;
            self.picker_target = None;
        }
        if pending {
            self.drop_pending_delete(cx);
        }
        self.refocus |= refocus;
    }

    /// Remembers the read marker the first time the conversation has messages,
    /// so the "New" divider stays where it was while the user reads.
    fn capture_marker(&mut self, cx: &App) {
        if self.open_marker.is_some() || self.ids.is_empty() {
            return;
        }
        let s = self.src(cx);
        if let Some(m) = s.opened_marker(&self.conversation) {
            self.open_marker = Some(m);
            return;
        }
        self.open_marker = Some(
            s.conversation(&self.conversation)
                .and_then(|c| c.unread.then(|| c.last_read.clone()).flatten()),
        );
    }

    /// Dividers, grouping and the top edge for the loaded window (once per
    /// window change). Whether the top edge or the "New" divider moved.
    fn recompute_layout(&mut self, cx: &App) -> bool {
        let now = crate::now_secs(cx);
        // Also without a window, so an empty pane is not mirrored on every
        // notification for a day that never matches.
        self.leads_day = timeline_dividers::local_day(now, &self.tz);
        let s = self.src(cx);
        let history = domain::timeline::HistoryStatus {
            pending: false,
            failed: s.history_failed(&self.conversation),
            loading_older: false,
        };
        let marker = self.open_marker.as_ref().and_then(|m| m.as_ref());
        let (layout, top) = domain::timeline::layout(
            s.window(&self.conversation),
            history,
            marker,
            s.self_user(),
            &self.tz,
            now,
        );
        // The top edge (it follows `has_more_before`) or the "New" divider
        // (it appears once the window reaches the marker) moved: rows measured
        // before are stale.
        let new_at = |rows: &[RowLayout]| rows.iter().position(|r| r.lead.new);
        let moved = new_at(&self.layout) != new_at(&layout);
        self.layout = layout;
        std::mem::replace(&mut self.top, top) != top || moved
    }

    /// The floating bar at the row's top right: React, Reply in thread, Save
    /// for later and More. It follows the board's four 28 px icon buttons on
    /// a raised, bordered ground.
    fn hover_bar(
        &self,
        ix: usize,
        id: &MessageId,
        saved: bool,
        theme: &themes::Theme,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors();
        let (threads, can_save) = {
            let session = self.src(cx);
            let caps = session.capabilities();
            (caps.threads, caps.saved)
        };
        let mut bar = div()
            .id(("timeline-hover-bar", ix))
            .debug_selector({
                let ts = id.ts.0.clone();
                move || format!("message-hover-bar-{ts}")
            })
            .role(gpui::Role::Toolbar)
            .aria_label(t!(l, "message-actions").into_owned())
            .absolute()
            .top(-themes::metrics::SPACE_5)
            .right(themes::metrics::SPACE_7)
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_1)
            .p(themes::metrics::SPACE_1)
            .rounded(themes::metrics::RADIUS_FLOATING)
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow_md();
        if threads {
            bar = bar.child(hover_bar_button(
                ix,
                id,
                MessageAction::ReplyInThread,
                false,
                colors,
                l,
                cx,
            ));
        }
        bar = bar.child(hover_bar_button(
            ix,
            id,
            MessageAction::AddReaction,
            false,
            colors,
            l,
            cx,
        ));
        if can_save {
            bar = bar.child(hover_bar_button(
                ix,
                id,
                if saved {
                    MessageAction::RemoveSaved
                } else {
                    MessageAction::Save
                },
                saved,
                colors,
                l,
                cx,
            ));
        }
        // More opens the menu; the bar stays while the menu is open.
        let this = cx.entity().downgrade();
        let target = id.clone();
        let label: SharedString = t!(l, "message-actions-more").into_owned().into();
        bar.child(
            crate::controls::icon_button_sized(
                ("timeline-hover-more", ix),
                crate::icon::IconName::More,
                label.clone(),
                crate::controls::IconButtonSize::Large,
                colors,
                move |_, cx| {
                    this.update(cx, |t, cx| {
                        // This press closed the menu from outside: leave it closed.
                        if !t.menu_just_closed.take(&target) {
                            t.open_menu(target.clone(), cx)
                        }
                    })
                    .ok();
                    cx.stop_propagation();
                },
            )
            .role(gpui::Role::Button)
            .aria_label(label)
            .debug_selector(|| "message-more".into()),
        )
        .into_any_element()
    }

    /// The plugins that add entries to message `id`'s plugins group.
    fn plugin_entries(&self, id: &MessageId, cx: &App) -> PluginEntries {
        let s = self.src(cx);
        match self.find(id, cx) {
            Some(m) => PluginEntries {
                preview: s.preview_offer(&m, cx),
                issue: s.issue_offer(&m, cx),
                actions: s.plugin_actions(&m, cx),
                shortcuts: s.message_shortcuts(&m, cx),
            },
            None => PluginEntries {
                preview: None,
                issue: None,
                actions: Vec::new(),
                shortcuts: Vec::new(),
            },
        }
    }

    /// The actions menu, a 300 px popover row per action: icon, label and the
    /// key the action is bound to, a divider between groups, Delete in danger.
    fn actions_menu(
        &self,
        ix: usize,
        id: &MessageId,
        actions: Vec<MessageAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let l = i18n::gpui::localizer(cx);
        let os = cx.platform_info().os;
        let hover = colors.element_hover;
        let mut rows: Vec<AnyElement> = Vec::with_capacity(actions.len() * 2);
        let mut group: Option<u8> = None;
        let mut plugin_entries: Option<PluginEntries> = None;
        for (slot, a) in actions.into_iter().enumerate() {
            let g = a.group();
            if group.is_some_and(|prev| prev != g) {
                rows.push(
                    div()
                        .my(themes::metrics::SPACE_3)
                        .mx(themes::metrics::SPACE_2)
                        .h(px(1.0))
                        .bg(colors.border)
                        .into_any_element(),
                );
            }
            // The plugin that adds an entry of the plugins' group, and the
            // entry's own title for a plugin's message action.
            let (plugin, title) = if g >= 3 {
                plugin_entries
                    .get_or_insert_with(|| self.plugin_entries(id, cx))
                    .entry(a)
            } else {
                (None, None)
            };
            if g >= 3 && group != Some(g) {
                // The board's "Plugins" heading (and "App shortcuts"); each
                // entry names its plugin or app.
                rows.push(
                    div()
                        .debug_selector(|| "message-actions-plugin".into())
                        .px(themes::metrics::SPACE_4)
                        .py(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::FONT_SIZE_2XS)
                        .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                        .text_color(parla_tokens(&theme).text_subtle)
                        .child(
                            if g == 3 {
                                t!(l, "message-actions-plugins")
                            } else {
                                t!(l, "message-actions-app-shortcuts")
                            }
                            .to_uppercase(),
                        )
                        .into_any_element(),
                );
            }
            group = Some(g);
            let label = match a {
                MessageAction::DeleteFile(n) => match self.find(id, cx) {
                    Some(m) => crate::message_actions::delete_file_label(&m, n, &l),
                    None => a.label(&l),
                },
                _ => title.map_or_else(|| a.label(&l), |t| t.to_string()),
            };
            let tag = plugin.map(|name| {
                div()
                    .debug_selector(move || format!("message-action-tag-{a:?}"))
                    .flex_none()
                    .max_w(themes::metrics::LAYOUT_POPOVER_MD / 3.0)
                    .truncate()
                    .px(themes::metrics::SPACE_3)
                    .rounded(themes::metrics::RADIUS_SM)
                    .bg(parla_tokens(&theme).bg_sunken)
                    .text_size(themes::metrics::FONT_SIZE_2XS)
                    .text_color(colors.text_muted)
                    .child(name)
            });
            let danger = a.danger().then(|| theme.status().error);
            let shortcut = action_shortcut(a, window, &self.focus, os);
            let target = id.clone();
            let row = div()
                .id(("timeline-action", ix.wrapping_mul(16).wrapping_add(slot)))
                .debug_selector(move || format!("message-action-{a:?}"))
                .role(gpui::Role::MenuItem)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .h(themes::metrics::LAYOUT_MENU_ROW_LG)
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::RADIUS_SM)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .hover(move |d| d.bg(hover))
                .when_some(danger, |d, c| d.text_color(c))
                .child(
                    crate::icon::Icon::new(a.icon())
                        .size(themes::metrics::ICON_SIZE_MD)
                        .color(danger.unwrap_or(colors.text_muted)),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(tag)
                .children(shortcut.map(|keys| {
                    crate::keycap::kbd(keys, colors.border, colors.text_muted, cx)
                        .bg(colors.surface_background)
                        .debug_selector(move || format!("message-action-key-{a:?}"))
                }));
            rows.push(
                crate::controls::on_activate(row, cx, move |this, w, cx| {
                    this.run_action(a, target.clone(), w, cx);
                })
                .into_any_element(),
            );
        }
        let menu = div()
            .id(("timeline-actions", ix))
            .debug_selector(|| "message-actions".into())
            .role(gpui::Role::Menu)
            .aria_label(t!(cx, "message-actions").into_owned())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if let Some(id) = this.menu.clone() {
                    this.menu_just_closed.closed(id);
                }
                this.close_menu(window, cx)
            }))
            .occlude()
            .w(themes::metrics::LAYOUT_POPOVER_MD)
            .p(themes::metrics::SPACE_3)
            .flex()
            .flex_col()
            .rounded(themes::metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .text_size(themes::metrics::FONT_SIZE_SM)
            .shadow_lg()
            .children(rows);
        // At the pointer after a right click. Otherwise anchored to a zero-size
        // box at the row's top right, so the menu's right edge lines up with
        // the hover bar's. It never takes layout space in the list.
        let anchored = match self.menu_at {
            Some(at) => gpui::anchored().position(at),
            None => gpui::anchored()
                .anchor(gpui::Anchor::TopRight)
                .offset(gpui::point(
                    -themes::metrics::SPACE_7,
                    themes::metrics::SPACE_8,
                )),
        };
        div()
            .id(("timeline-actions-anchor", ix))
            .absolute()
            .top_0()
            .right_0()
            .w(px(0.0))
            .h(px(0.0))
            .child(
                gpui::deferred(
                    anchored
                        .snap_to_window_with_margin(themes::metrics::SPACE_2)
                        .child(menu),
                )
                .beyond_window(),
            )
            .into_any_element()
    }

    /// Views with host-kept preview state (for tests: it stays bounded).
    pub fn preview_views(&self) -> usize {
        self.previews.values().map(|row| row.uis.len()).sum()
    }

    /// The link preview cards of row `ix`, asked from the source as the row
    /// is drawn. A change since the row was last drawn (a card arrived, a
    /// loading one became ready) lays the rows out again on the next frame.
    fn render_link_previews(
        &mut self,
        ix: usize,
        theme: &themes::Theme,
        l: &i18n::Localizer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, Vec<SharedString>)> {
        // A read of the session: a write while drawing would rebuild every
        // view that reads it.
        let (id, previews, starter) = {
            let session = self.src(cx);
            let m = session.window(&self.conversation)?.messages().get(ix)?;
            let previews = session.link_previews(m, cx);
            let starter = if self.start_pending.get() {
                None
            } else {
                session.link_preview_starter(cx)
            };
            (m.id.clone(), previews, starter)
        };
        if let Some(start) = starter {
            // After the frame, not inside it.
            self.start_pending.set(true);
            let pending = self.start_pending.clone();
            cx.defer(move |cx| {
                pending.set(false);
                start(cx);
            });
        }
        let remeasure = |window: &mut Window, cx: &mut Context<Self>| {
            cx.on_next_frame(window, |this, _, cx| {
                this.remeasure_all();
                cx.notify();
            });
        };
        if previews.is_empty() {
            // The cards this row had are gone: its state goes too.
            if self.previews.remove(&id).is_some() {
                remeasure(window, cx);
            }
            return None;
        }
        let sig = previews_signature(&previews, cx);
        let row = self.previews.entry(id.clone()).or_default();
        if row.sig != sig {
            row.sig = sig;
            remeasure(window, cx);
        }
        row.uis
            .retain(|(view, _)| previews.iter().any(|p| &p.view == view));
        let mut cards = div()
            .id(("link-previews", ix))
            .pl(crate::message_row::body_indent())
            .pr(themes::metrics::SPACE_7)
            .pb(themes::metrics::SPACE_2)
            .flex()
            .flex_col()
            // A click inside a card is the card's, not a selection of the row.
            .on_click(|_, _, cx| cx.stop_propagation());
        for p in &previews {
            let ui = match row.uis.iter().find(|(view, _)| view == &p.view) {
                Some((_, ui)) => ui.clone(),
                None => {
                    let ui = ViewUi::new();
                    ui.set_view(&p.view);
                    let this = cx.entity().downgrade();
                    ui.set_on_change(move |_, cx| {
                        this.update(cx, |t, cx| {
                            t.remeasure_all();
                            cx.notify();
                        })
                        .ok();
                    });
                    row.uis.push((p.view.clone(), ui.clone()));
                    ui
                }
            };
            ui.set_open_url(self.open_url.clone());
            ui.set_link_gate(p.links.clone());
            let (session, view) = (self.session.clone(), p.view.clone());
            let on_event: crate::plugin_view::OnViewEvent = Rc::new(move |event, _, cx| {
                session.update(cx, |s, cx| s.link_preview_event(&view, event, cx))
            });
            let on_open_code = match &p.state {
                LinkPreviewState::Ready(tree) if crate::plugin_view::offers_code(&p.url, tree) => {
                    let (this, url, tree, msg) = (
                        cx.entity().downgrade(),
                        p.url.clone(),
                        tree.clone(),
                        id.clone(),
                    );
                    let open: crate::plugin_view::OnOpenCode = Rc::new(move |_, cx| {
                        let Some(code) = crate::plugin_view::preview_code(&url, &tree) else {
                            return;
                        };
                        this.update(cx, |t, cx| t.open_preview_code(code, msg.clone(), cx))
                            .ok();
                    });
                    Some(open)
                }
                _ => None,
            };
            cards = cards.child(crate::plugin_view::link_preview_card(
                p,
                &ui,
                on_event,
                on_open_code,
                theme,
                l,
                window,
                cx,
            ));
        }
        // A link with a ready plugin card does not also get the provider's.
        let replaced = previews
            .iter()
            .filter(|p| matches!(p.state, LinkPreviewState::Ready(_)))
            .map(|p| p.url.clone())
            .collect();
        Some((cards.into_any_element(), replaced))
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.rendered += 1;
        // What of this row is fading in, sampled before the row borrows the
        // session.
        let (failed_t, divider_t) = {
            let key = self.keys.get(ix);
            let mut sample = |part| {
                key.and_then(|k| self.motion.run(k, part))
                    .map(|r| r.sample(window, cx))
            };
            (sample(RowPart::Failed), sample(RowPart::Divider))
        };
        if ix == 0 {
            // The oldest loaded message is on screen: the top was reached.
            let view = cx.entity();
            cx.defer(move |cx| {
                view.update(cx, |t, cx| t.maybe_load_older(cx));
            });
        }
        let theme = cx.theme().clone();
        let l = i18n::gpui::localizer(cx);
        if self.jump_label.0.as_ref() != Some(l.locale()) {
            self.jump_label = (
                Some(l.locale().clone()),
                t!(l, "timeline-jump-date").into_owned().into(),
            );
        }
        // In a collapsed conversation a message's previews wait behind "Show
        // previews" until the user shows them. `plugin_previews` says whether
        // the row has plugin cards to hide; the provider's cards are counted
        // below, once its text is parsed.
        let (hide_previews, plugin_previews) = if self.collapsed {
            let session = self.src(cx);
            match session
                .window(&self.conversation)
                .and_then(|w| w.messages().get(ix))
                .filter(|m| !self.previews_revealed.contains(&m.id))
            {
                Some(m) => (true, !session.link_previews(m, cx).is_empty()),
                None => (false, false),
            }
        } else {
            (false, false)
        };
        // Built first: drawing a plugin's tree needs the app, which the
        // message borrowed below keeps for the rest of the row.
        let (link_previews, replaced_cards) = if hide_previews {
            (None, None)
        } else {
            self.render_link_previews(ix, &theme, &l, window, cx)
                .unzip()
        };
        let replaced_cards = replaced_cards.unwrap_or_default();
        let session_entity = self.session.clone();
        // The hover bar and the actions menu need `cx` mutably, so they are
        // built before the row borrows the session for the rest of the render.
        // Only the hovered or menu-open row clones its id; every other row
        // reads the message by reference and allocates nothing here.
        let pre = self
            .src(cx)
            .window(&self.conversation)
            .and_then(|w| w.messages().get(ix))
            .and_then(|m| {
                let menu_open = self.menu.as_ref() == Some(&m.id);
                let hovered = m.state == DeliveryState::Delivered
                    && (self.hovered.as_ref() == Some(&m.id) || menu_open);
                hovered.then(|| (m.id.clone(), m.saved, menu_open))
            });
        // The date menu of this row's day divider (the one row whose divider
        // has it open builds it; the others only clone the timestamp).
        let day_ts = if self.layout.get(ix).is_some_and(|r| r.lead.day.is_some()) {
            self.src(cx)
                .window(&self.conversation)
                .and_then(|w| w.messages().get(ix))
                .map(|m| m.id.ts.clone())
        } else {
            None
        };
        let date_menu = match &day_ts {
            Some(ts) if self.date_menu.as_ref().is_some_and(|d| &d.ix_ts == ts) => {
                self.render_date_menu(&theme, &l, cx)
            }
            _ => None,
        };
        let hovered = pre.is_some();
        // The keyboard's way in (board A11yFocus): on the selected row, while
        // the timeline has the focus and no menu or hover bar shows.
        let enter_hint = (!hovered
            && self.menu.is_none()
            && self.focus.is_focused(window)
            && self
                .src(cx)
                .window(&self.conversation)
                .and_then(|w| w.messages().get(ix))
                .is_some_and(|m| self.selected.as_ref() == Some(&m.id)))
        .then(|| {
            let colors = theme.colors();
            let tokens = parla_tokens(&theme);
            div()
                .debug_selector(|| "timeline-enter-hint".into())
                .absolute()
                .top(themes::metrics::SPACE_3)
                .right(themes::metrics::SPACE_7)
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_2)
                .px(themes::metrics::SPACE_3)
                .py(themes::metrics::SPACE_1)
                .rounded(themes::metrics::RADIUS_SM)
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .text_size(themes::metrics::FONT_SIZE_2XS)
                .text_color(tokens.text_subtle)
                .child(t!(l, "timeline-enter-actions").into_owned())
        });
        let (hover_bar, actions_menu) = match pre {
            // Every delivered message offers at least Add reaction, Mark unread
            // and Open in new window, so the hover bar needs no per-row lookup;
            // the full list is only built for the one row whose menu is open.
            Some((pre_id, pre_saved, menu_open)) => {
                let hover_bar = self.hover_bar(ix, &pre_id, pre_saved, &theme, &l, cx);
                let actions_menu = if menu_open {
                    let actions = self.actions(&pre_id, cx);
                    Some(self.actions_menu(ix, &pre_id, actions, window, cx))
                } else {
                    None
                };
                (Some(hover_bar), actions_menu)
            }
            None => (None, None),
        };
        let session = self.src(cx);
        let Some(msgs) = session.window(&self.conversation).map(|w| w.messages()) else {
            return div().into_any_element();
        };
        let Some(m) = msgs.get(ix) else {
            return div().into_any_element();
        };
        let grouped = self.layout.get(ix).is_some_and(|r| r.grouped);
        let total = msgs.len();
        let author_member = m.author.as_ref().and_then(|u| session.member(u));
        let author = author_name(author_member, &l);
        // An open thread reads as selected: the root row and its summary pill
        // show the open state (Thread board).
        let thread_open = session.thread_open(&m.id);
        let selected = thread_open
            || self.selected.as_ref() == Some(&m.id)
            || self.highlighted.as_ref() == Some(&m.id);
        let is_bot = author_member.is_some_and(|m| m.is_bot);
        let id = m.id.clone();
        let id_for_pills = m.id.clone();
        let motion = self.reaction_motion.frame(
            &m.id,
            cx.background_executor().now(),
            crate::motion::still(cx),
        );
        // A row keeps its pill line while its last pill leaves.
        let has_reactions = !m.reactions.is_empty() || motion.is_some();
        let msg_files = m.files.clone();
        // Attachments are the first thing in the row: the hover bar at its top
        // right would cover them.
        let bare = m.text.is_empty();
        let delivered = m.state == DeliveryState::Delivered;
        let parser = session.content();
        let (rich, code) = self.cache.get_or_parse_with_code(m, parser.as_ref());
        // The "(edited)" mark is appended inline to the body's last text run.
        let edited_mark = m
            .edited
            .is_some()
            .then(|| domain::timeline::edited_text(&l).into_owned());
        // A pending row dims through the inherited text colour, which does not
        // reach the colours the rich text sets itself; fade them over the row's
        // ground instead (main's group opacity, one paint each).
        let queued = session.offline();
        let strength = crate::message_row::row_opacity(&m.state, queued);
        // A notice reads quieter than a person's message.
        let system_line = crate::message_row::headerless(m);
        let mut base_colors = RichColors::from_theme(&theme);
        if system_line {
            base_colors.text = base_colors.muted;
        }
        let colors = crate::message_row::rich_colors(
            base_colors,
            &m.state,
            queued,
            theme.colors().background,
        );
        let mut rcx = RichTextCx::new(session, colors, l.clone(), self.tz.clone());
        rcx.message = Some(m.id.clone());
        rcx.clock = self.clock;
        rcx.code_font = self.code_font.clone();
        rcx.id = crate::rich_text::element_key(&m.id);
        rcx.on_open_url = self.open_url.clone();
        rcx.suffix = edited_mark.as_deref();
        rcx.code = Some(&code);
        rcx.replaced_cards = &replaced_cards;
        rcx.hide_cards = hide_previews;
        let offer_previews =
            hide_previews && (plugin_previews || crate::rich_text::has_previews(&rich));
        // Emoji and images are leaves that ignore the text colour; their own
        // opacity dims them like main's group opacity, and nothing overlaps.
        let dimmed_image = |src: &ImageRef, alt: &str| media::image_hook_dimmed(src, alt, strength);
        let dimmed_emoji = |src: &ImageRef, alt: &str| media::emoji_hook_dimmed(src, alt, strength);
        if media::has_image_cache(cx) {
            if strength < 1.0 {
                rcx.image = Some(&dimmed_image);
                rcx.emoji = Some(&dimmed_emoji);
            } else {
                rcx.image = Some(&media::image_hook);
                rcx.emoji = Some(&media::emoji_hook);
            }
        }
        let for_user = session_entity.clone();
        let failed_actions = {
            let (retry, discard) = (session_entity.clone(), session_entity.clone());
            crate::message_row::failed_actions_for(
                m,
                move |id, cx| retry.update(cx, |s, cx| s.retry_send(id, cx)),
                move |id, cx| discard.update(cx, |s, cx| s.discard_send(id, cx)),
                cx,
            )
        };
        let for_author = session_entity.clone();
        let for_group = session_entity.clone();
        let for_control = session_entity.clone();
        let (open_c, open_u, join, open_g, on_control) = self
            .row_fns
            .get_or_insert_with(|| {
                let for_live_call = session_entity.clone();
                (
                    Rc::new(move |id, _, cx| {
                        session_entity.update(cx, |s, cx| s.open_conversation(id, cx))
                    }),
                    Rc::new(move |user, _, cx| {
                        for_user.update(cx, |s, cx| s.open_profile(user, cx))
                    }),
                    Rc::new(move |c, _, cx| {
                        for_live_call.update(cx, |s, cx| s.join_live_call(c, cx))
                    }),
                    Rc::new(move |g, _, cx| for_group.update(cx, |s, cx| s.open_user_group(g, cx))),
                    Rc::new(move |p: crate::rich_text::ControlPress, _, cx| {
                        for_control.update(cx, |s, cx| {
                            s.interact(
                                domain::Input::PressControl {
                                    message: p.message,
                                    control: p.control,
                                    input: p.input,
                                },
                                cx,
                            )
                        })
                    }),
                )
            })
            .clone();
        rcx.on_open_conversation = Some(open_c);
        rcx.on_open_user = Some(open_u);
        rcx.on_open_group = Some(open_g);
        rcx.on_join_live_call = Some(join);
        rcx.on_control = Some(on_control);
        rcx.controls_enabled = session.capabilities().interactive_controls;
        let author_id = m.author.clone();
        let avatar = author_member.and_then(|mem| {
            mem.avatar_for(themes::metrics::LAYOUT_MSG_AVATAR.as_f32())
                .cloned()
        });
        let bot = author_member.is_some_and(|mem| mem.is_bot);
        let status = author_member
            .and_then(|mem| mem.status.as_ref())
            .filter(|st| domain::status_visible(st, crate::now_secs(cx)))
            .and_then(|st| st.emoji.as_ref())
            .and_then(|e| e.unicode.clone())
            .map(SharedString::from);
        let author_link = author_id.map(|u| AuthorLink {
            key: SharedString::from(m.id.ts.0.clone()),
            on_click: Rc::new(move |_, cx| {
                for_author.update(cx, |s, cx| s.open_profile(u.clone(), cx))
            }),
        });
        let mention = domain::timeline::mentions_user(m, session.self_user());
        let time: SharedString = format_time(&m.id.ts, self.clock, &self.tz, &l).into();
        // The accessible name and description share the row's strings (no copy).
        let (a11y_name, a11y_time) = (crate::message_row::row_name(m, &author), time.clone());
        let inline = self
            .inline
            .as_ref()
            .filter(|_| self.editing.as_ref() == Some(&m.id))
            .map(|(e, _)| e.clone().into_any_element());
        let gutter_tip = (grouped && self.hovered.as_ref() == Some(&m.id)).then(|| {
            crate::message_row::format_date_time(&m.id.ts, self.clock, &self.tz, &l).into()
        });
        let row = MessageRow {
            failed_opacity: failed_t,
            rich: Some(inline.unwrap_or_else(|| {
                let el = render_rich_text(&rich, &rcx);
                if system_line {
                    // Plain runs inherit the text colour: set it here too.
                    div()
                        .debug_selector(|| "message-notice".into())
                        .text_color(theme.colors().text_muted)
                        .child(el)
                        .into_any_element()
                } else {
                    el
                }
            })),
            author,
            status,
            org: crate::external::org_label(author_member, &l),
            is_bot,
            author_link,
            time,
            // `rich` is set, so the plain text is never shown.
            text: SharedString::default(),
            state: m.state.clone(),
            queued,
            failed_actions,
            grouped,
            selected,
            editing: self.editing.as_ref() == Some(&m.id),
            ground: theme.colors().background,
            density: self.density,
            show_avatar: self.show_avatars,
            avatar,
            bot,
            inset: themes::metrics::SPACE_7,
            pad_y: None,
            gutter_tip,
        }
        .render(&theme, &l);
        let colors = theme.colors();
        // The pointer's row sits on the hover ground (the mention tint wins, as
        // on the board, and the selection's surface already paints its own).
        let editing = self.editing.as_ref() == Some(&m.id);
        let hover_ground =
            (!selected && !mention && !editing && hovered).then_some(colors.element_hover);
        let broadcast_line = if session.capabilities().threads && m.broadcast {
            let w = session.window(&self.conversation);
            self.broadcasts.get_or_build(
                &self.conversation,
                m,
                w.map_or(0, |w| w.revision()),
                &l,
                || w.map_or(&[][..], |w| w.messages()),
                |r| root_snippet(session, r),
            )
        } else {
            None
        }
        .map(|line| {
            let root = line.root.clone();
            let label = line.label.clone();
            let line = div()
                .id(("timeline-broadcast", ix))
                .debug_selector(|| "thread-broadcast-context".into())
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .pl(crate::message_row::body_indent())
                .pr(themes::metrics::SPACE_7)
                .pt(themes::metrics::SPACE_2)
                .text_size(themes::metrics::FONT_SIZE_XS)
                .text_color(colors.text_muted)
                .hover(|h| h.text_color(colors.text_accent))
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .child(label);
            crate::controls::on_activate(line, cx, move |this, _, cx| {
                this.open_thread(root.clone(), cx)
            })
        });
        let mut el = div()
            .id(("timeline-row", ix))
            // A message is an article in the list, named by its author and
            // time, with its place in the loaded history (board A11yFocus).
            .role(gpui::Role::Article)
            .aria_label(a11y_name)
            .aria_description(a11y_time)
            .aria_position_in_set(ix + 1)
            .aria_size_of_set(total)
            .relative()
            .on_hover(cx.listener({
                let target = id_for_pills.clone();
                move |this, hovered: &bool, _, cx| {
                    // The "..." button follows the pointer: only the hovered
                    // row builds it.
                    if *hovered {
                        if this.hovered.as_ref() != Some(&target) {
                            this.hovered = Some(target.clone());
                            cx.notify();
                        }
                    } else if this.hovered.as_ref() == Some(&target) {
                        this.hovered = None;
                        cx.notify();
                    }
                }
            }))
            .debug_selector(|| format!("timeline-row-{}", id.ts.0))
            .w_full()
            // The tint spans the whole message (reactions, files, thread summary).
            .when_some(
                mention_tint(
                    mention,
                    selected,
                    parla_tokens(&theme).message_mention_background,
                ),
                |d, c| d.bg(c),
            )
            .when_some(hover_ground, |d, c| d.bg(c))
            // The message being edited sits on the accent-soft ground.
            .when(editing, |d| d.bg(colors.accent_soft))
            .children(broadcast_line)
            .child(row)
            // A private reply says so under its text.
            .when(m.ephemeral, |d| {
                d.child(
                    div()
                        .debug_selector(|| "message-ephemeral".into())
                        .pl(crate::message_row::body_indent())
                        .pb(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::FONT_SIZE_XS)
                        .text_color(colors.text_muted)
                        .child(domain::timeline::ephemeral_text(&l).into_owned()),
                )
            })
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.modifiers().alt {
                    this.mark_unread(id.clone(), cx);
                } else {
                    this.select(Some(id.clone()), cx);
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener({
                    let target = id_for_pills.clone();
                    move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        this.menu = Some(target.clone());
                        this.menu_at = Some(ev.position);
                        this.select(Some(target.clone()), cx);
                    }
                }),
            );
        if !msg_files.is_empty() {
            let mut cards = div()
                .pl(crate::message_row::body_indent())
                .pr(if bare {
                    themes::metrics::SPACE_7 + hover_bar_width()
                } else {
                    themes::metrics::SPACE_7
                })
                .flex()
                .flex_col();
            // Two or more files get a header and share one strip; clips and
            // snippets need their own card under it.
            let multi = msg_files.len() >= 2;
            let folded = multi && self.folded.contains(&id_for_pills);
            if multi {
                cards = cards.child(self.attachments_header(
                    ix,
                    &id_for_pills,
                    &msg_files,
                    folded,
                    colors,
                    &l,
                    cx,
                ));
                let tiles: Vec<(usize, &FileRef)> = msg_files
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| tiled(f))
                    .collect();
                if !folded && !tiles.is_empty() {
                    cards = cards.child(self.attachment_strip(
                        &tiles,
                        &id_for_pills,
                        rcx.id,
                        &theme,
                        &l,
                        delivered,
                        window,
                        cx,
                    ));
                }
            }
            let shown = if folded { &[][..] } else { &msg_files[..] };
            for (fi, f) in shown.iter().enumerate() {
                if multi && tiled(f) {
                    continue;
                }
                if !self.videos_inline.contains(&f.id)
                    && let Some(row) = files::video_row(f)
                {
                    let (play_this, play_file, play_msg) =
                        (cx.entity(), f.clone(), id_for_pills.clone());
                    let (dl_this, dl_file) = (cx.entity(), f.clone());
                    cards = cards.child(files::render_video_row(
                        &row,
                        &theme,
                        &l,
                        ("file-card", rcx.id.wrapping_mul(64).wrapping_add(fi)),
                        &f.id.0.clone().into(),
                        move |_, cx| {
                            play_this.update(cx, |t, cx| {
                                t.play_inline(play_file.clone(), play_msg.clone(), cx)
                            })
                        },
                        move |_, cx| {
                            dl_this.update(cx, |t, cx| {
                                let f = dl_file.clone();
                                t.session.update(cx, |s, cx| s.download(&f, cx))
                            })
                        },
                    ));
                    continue;
                }
                let expanded = self.snippets_expanded.contains(&f.id);
                let c = match self.snippet_card(f, expanded) {
                    Some(s) => files::Card::Snippet(s),
                    None => files::card_with(
                        f,
                        self.effective_inline(),
                        self.revealed.contains(&f.id),
                        false,
                    ),
                };
                // A clip in a collapsed conversation waits for a click first.
                let c = if self.collapsed
                    && matches!(c, files::Card::Clip { .. })
                    && !self.revealed.contains(&f.id)
                    && !self.clips.contains_key(&f.id)
                {
                    files::collapsed_clip(f)
                } else {
                    c
                };
                let card_id = ("file-card", rcx.id.wrapping_mul(64).wrapping_add(fi));
                if let files::Card::Snippet(s) = &c {
                    let (this, toggle_id) = (cx.entity(), f.id.clone());
                    let (dl_this, dl_file) = (cx.entity(), f.clone());
                    let (open_this, open_file, open_msg) =
                        (cx.entity(), f.clone(), id_for_pills.clone());
                    cards = cards.child(snippet::render_snippet(
                        s,
                        &theme,
                        &l,
                        card_id,
                        gpui::SharedString::from(f.id.0.clone()),
                        self.code_font.clone(),
                        snippet::SnippetActions {
                            toggle: Box::new(move |_, cx| {
                                this.update(cx, |t, cx| t.toggle_snippet(toggle_id.clone(), cx))
                            }),
                            download: Box::new(move |_, cx| {
                                dl_this.update(cx, |t, cx| {
                                    let f = dl_file.clone();
                                    t.session.update(cx, |s, cx| s.download(&f, cx))
                                })
                            }),
                            open: Box::new(move |_, cx| {
                                open_this.update(cx, |t, cx| {
                                    t.open_code(open_file.clone(), open_msg.clone(), cx)
                                })
                            }),
                        },
                        cx,
                    ));
                    continue;
                }
                if let Some(ctl) = self.clips.get_mut(&f.id) {
                    self.clips_seen.insert(f.id.clone());
                    ctl.tick();
                    if ctl.take_cue_changed() {
                        // A caption of another length can change the row height.
                        cx.on_next_frame(window, |this, _, cx| {
                            this.remeasure_all();
                            cx.notify();
                        });
                    }
                    // Frames and the position move only while playing (or
                    // just after a seek while paused); otherwise nothing is
                    // requested.
                    if ctl.wants_frame() {
                        window.request_animation_frame();
                    }
                    if let Some(card) =
                        clip::render_open_clip(ctl, &self.clip_seek_focus, &theme, &l, card_id)
                        && let Some(on) = ctl.on()
                    {
                        // Texts and the handler come from the controller, so
                        // a playing frame builds and clones nothing here.
                        let (click, keys) = (on.clone(), on.clone());
                        let sel = f.id.0.clone();
                        // With captions on, the transcript sits beside the
                        // player (under it when the row is narrow).
                        let transcript = clip::render_transcript(ctl, &theme, &l);
                        cards = cards.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_start()
                                .gap(themes::metrics::SPACE_4)
                                .child(
                                    clip_card_focus(card, colors)
                                        .debug_selector(move || format!("file-card-{sel}"))
                                        .on_click(move |_, window, cx| {
                                            click(ClipControl::PlayPause, window, cx);
                                        })
                                        .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                                            if let Some(k) = clip_key_of(ev)
                                                && keys(ClipControl::Key(k), window, cx)
                                            {
                                                cx.stop_propagation();
                                            }
                                        }),
                                )
                                .children(transcript),
                        );
                        continue;
                    }
                }
                let file = f.clone();
                let msg_id = id_for_pills.clone();
                let is_clip = matches!(c, files::Card::Clip { .. });
                let (dl_this, dl_file) = (cx.entity(), f.clone());
                let mut card = match self.clips.get(&f.id) {
                    Some(ctl) if is_clip => clip::render_clip(&c, ctl.state(), &theme, &l, card_id),
                    _ => {
                        if is_clip {
                            self.clips_seen.insert(f.id.clone());
                        }
                        files::render_card(
                            &c,
                            &theme,
                            &l,
                            card_id,
                            &f.id.0.clone().into(),
                            move |_, cx| {
                                dl_this.update(cx, |t, cx| {
                                    let f = dl_file.clone();
                                    t.session.update(cx, |s, cx| s.download(&f, cx))
                                });
                            },
                        )
                    }
                };
                if is_clip {
                    // Space plays or pauses, Left and Right seek, M mutes.
                    let (kf, km) = (f.clone(), msg_id.clone());
                    card = clip_card_focus(card, colors).on_key_down(cx.listener(
                        move |this, ev: &gpui::KeyDownEvent, _, cx| {
                            if let Some(k) = clip_key_of(ev)
                                && this.clip_key(kf.clone(), km.clone(), k, cx)
                            {
                                cx.stop_propagation();
                            }
                        },
                    ));
                }
                if c != files::Card::Tombstone {
                    let sel = f.id.0.clone();
                    card = card.debug_selector(move || format!("file-card-{sel}"));
                    if let files::Card::List { name } | files::Card::Canvas { name } = &c {
                        // A list or canvas card opens its viewer: a tab stop
                        // that Enter and Space activate, named for a screen
                        // reader.
                        card = card
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(crate::controls::focus_style(colors))
                            .role(gpui::Role::Button)
                            .aria_label(SharedString::from(name.to_string()))
                            // Enter is the timeline's "message actions" key and
                            // would win over the keyboard click: the card takes
                            // it first. Space clicks through the card's focus.
                            .on_action({
                                let (kf, km) = (file.clone(), msg_id.clone());
                                cx.listener(move |this, _: &OpenActions, _, cx| {
                                    this.file_click(kf.clone(), km.clone(), cx);
                                    cx.stop_propagation();
                                })
                            });
                    }
                    card = card.on_click(cx.listener(move |this, _, _, cx| {
                        this.file_click(file.clone(), msg_id.clone(), cx)
                    }));
                }
                cards = cards.child(card);
            }
            el = el.child(cards);
        }
        el = el.children(link_previews);
        if offer_previews {
            let target = id_for_pills.clone();
            let row = div()
                .id(("timeline-show-previews", ix))
                .debug_selector(|| "timeline-show-previews".into())
                .role(gpui::Role::Button)
                .aria_label(t!(l, "timeline-show-previews").into_owned())
                .pl(crate::message_row::body_indent())
                .pr(themes::metrics::SPACE_7)
                .pb(themes::metrics::SPACE_2)
                .text_size(themes::metrics::FONT_SIZE_XS)
                .text_color(colors.text_muted)
                .cursor_pointer()
                .hover(|h| h.text_color(colors.text_accent))
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .child(t!(l, "timeline-show-previews").into_owned());
            el = el.child(crate::controls::on_activate(row, cx, move |this, _, cx| {
                this.previews_revealed.insert(target.clone());
                this.remeasure_all();
                cx.notify();
            }));
        }
        if self.remind_menu.as_ref() == Some(&id_for_pills) {
            // "Remind me about this": the presets, each a tab stop.
            let mut strip = div()
                .id(("timeline-remind", ix))
                .debug_selector(|| "message-remind-presets".into())
                .pl(crate::message_row::body_indent())
                .pr(themes::metrics::SPACE_7)
                .pb_1()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_xs()
                // Escape closes the presets, the focus back on the timeline.
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, w, cx| {
                    if ev.keystroke.key == "escape" {
                        this.close_remind(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .text_color(colors.text_muted)
                        .child(MessageAction::RemindMe.label(&l)),
                );
            let zone = self.remind_zone(cx);
            for (i, p) in domain::RemindPreset::ALL.into_iter().enumerate() {
                let target = id_for_pills.clone();
                let chip = div()
                    .id((
                        "timeline-remind-preset",
                        rcx.id.wrapping_mul(8).wrapping_add(i),
                    ))
                    .debug_selector(move || format!("message-remind-preset-{i}"))
                    .px(themes::metrics::SPACE_4)
                    .py(themes::metrics::SPACE_1)
                    .rounded(themes::metrics::RADIUS_FULL)
                    .border_1()
                    .border_color(colors.border)
                    .text_color(colors.text_accent)
                    .cursor_pointer()
                    .focus_visible(crate::controls::focus_style(colors))
                    .child(crate::reminders_view::preset_label(
                        p, &zone, self.clock, cx,
                    ));
                let chip = if i == 0 {
                    chip.track_focus(&self.remind_first)
                } else {
                    chip.tab_stop(true).focusable()
                };
                strip = strip.child(crate::controls::on_activate(
                    chip,
                    cx,
                    move |this, w, cx| {
                        this.remind(target.clone(), p, cx);
                        w.focus(&this.focus, cx);
                    },
                ));
            }
            let me = cx.entity();
            strip = strip.child(
                crate::controls::icon_button_sized(
                    ("timeline-remind-close", ix),
                    crate::icon::IconName::X,
                    t!(l, "timeline-remind-close").into_owned(),
                    crate::controls::IconButtonSize::Small,
                    colors,
                    move |w, cx| me.update(cx, |this, cx| this.close_remind(w, cx)),
                )
                .debug_selector(|| "message-remind-close".into()),
            );
            el = el.child(strip);
        }
        // Read while `m` is still borrowed from the session. Kept between
        // frames: a redraw builds no label, name or relative time again.
        let summary = if session.capabilities().threads {
            self.summaries
                .get_or_build(m, |u| session.member(u), crate::now_secs(cx), &l)
        } else {
            None
        };
        if has_reactions {
            let pills = self.reaction_pills_of(m, cx);
            let motion = motion.map(|mut f| {
                window.request_animation_frame();
                f.resolve_images(|c| session.custom_emoji_image(c));
                f
            });
            el = el.child(pills_row(
                ix,
                &id_for_pills,
                pills,
                cx,
                Self::toggle_reaction,
                Some(Self::open_picker),
                Self::reaction_names,
                motion,
            ));
        }
        if let Some(s) = summary {
            let target = id_for_pills.clone();
            let trailing: SharedString = if thread_open {
                t!(l, "thread-summary-open").into_owned().into()
            } else {
                s.last_reply.clone()
            };
            let s = &s.summary;
            let mut stack = div()
                .debug_selector(|| "thread-summary-avatars".into())
                .flex()
                .items_center();
            for (i, a) in s.authors.iter().enumerate() {
                stack = stack.child(
                    div()
                        .when(i > 0, |d| d.ml(-themes::metrics::SPACE_3))
                        .rounded(themes::metrics::RADIUS_AVATAR)
                        // The stack's ring is the ground it sits on, not a layout border.
                        .shadow(vec![gpui::BoxShadow {
                            color: colors.background,
                            offset: gpui::point(px(0.0), px(0.0)),
                            blur_radius: px(0.0),
                            spread_radius: themes::metrics::SPACE_1,
                            inset: false,
                        }])
                        .child(crate::message_row::avatar_decorative(
                            a.name.clone(),
                            a.initials.clone(),
                            &theme,
                            themes::metrics::LAYOUT_AVATAR_THREAD,
                            a.image.as_ref(),
                        )),
                );
            }
            let pill = div()
                .id(("thread-summary", ix))
                .debug_selector(|| format!("thread-open-{}", id_for_pills.ts.0))
                .role(gpui::Role::Button)
                .aria_label(s.label.clone())
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_4)
                .mt(themes::metrics::SPACE_3)
                .pl(themes::metrics::SPACE_2)
                .pr(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_2)
                .rounded(themes::metrics::RADIUS_MD)
                .border_1()
                .border_color(if thread_open {
                    colors.element_background
                } else {
                    gpui::transparent_black()
                })
                .bg(if thread_open {
                    colors.accent_soft
                } else {
                    gpui::transparent_black()
                })
                .text_size(themes::metrics::FONT_SIZE_SM)
                .when(!thread_open, |d| {
                    d.hover(|h| h.border_color(colors.border).bg(colors.surface_background))
                })
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .child(stack)
                .child(
                    div()
                        .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                        .text_color(if thread_open {
                            parla_tokens(&theme).accent_soft_text
                        } else {
                            colors.text_accent
                        })
                        .child(s.label.clone()),
                )
                .when(!trailing.is_empty(), |d| {
                    d.child(
                        div()
                            .when(thread_open, |d| {
                                d.debug_selector(|| "thread-summary-open".into())
                            })
                            .text_size(themes::metrics::FONT_SIZE_XS)
                            .text_color(parla_tokens(&theme).text_subtle)
                            .child(trailing),
                    )
                });
            el = el.child(
                div()
                    .pl(crate::message_row::body_indent())
                    .pr(themes::metrics::SPACE_7)
                    .pb_1()
                    .child(crate::controls::on_activate(
                        pill,
                        cx,
                        move |this, _, cx| this.open_thread(target.clone(), cx),
                    )),
            );
        }
        // Last, so the floating bar and the menu paint above attachments.
        el = el
            .children(hover_bar)
            .children(enter_hint)
            .children(actions_menu);
        let lead = self.layout.get(ix).map(|r| r.lead).unwrap_or_default();
        // The intro needs the first page in: a live message that arrives
        // before it is not the start of history.
        let intro = if ix == 0 && self.top == TopEdge::Intro {
            self.render_intro(false, cx)
        } else {
            None
        };
        if lead.day.is_none() && !lead.new && intro.is_none() {
            return el.into_any_element();
        }
        let mut col = div().w_full().flex().flex_col().children(intro);
        if let Some(day) = lead.day {
            let ts = day_ts.clone();
            col = col.child(timeline_dividers::render_day(
                ix,
                timeline_dividers::day_text(day, &self.tz, &l),
                self.jump_label.1.clone(),
                &theme,
                |pill| match ts {
                    Some(ts) => crate::controls::on_activate(pill, cx, move |this, window, cx| {
                        this.toggle_date_menu(ts.clone(), window, cx)
                    }),
                    None => pill,
                },
                date_menu,
            ));
        }
        if lead.new {
            let new = timeline_dividers::render_new(&l, &theme);
            col = col.child(match divider_t {
                Some(t) => div().w_full().opacity(t).child(new).into_any_element(),
                None => new,
            });
        }
        col.child(el).into_any_element()
    }
}

/// The one-line text of a thread root, for the context line of its broadcast
/// replies.
fn root_snippet<S: TimelineSource>(s: &S, root: &Message) -> String {
    let none = domain::UserGroups::default();
    let groups = s.workspace_state().map_or(&none, |w| &w.user_groups);
    crate::message_row::preview_text(s.content().as_ref(), root, groups)
}

/// The width of the hover bar at its widest: four buttons, the gaps, the
/// padding and the border.
fn hover_bar_width() -> Pixels {
    themes::metrics::LAYOUT_TITLEBAR_BUTTON * 4.0 + themes::metrics::SPACE_1 * 5.0 + px(1.0) * 2.0
}

/// One icon button of the message hover bar: a tab stop with the focus ring,
/// a tooltip, and its accessible label.
fn hover_bar_button<S: TimelineSource + 'static>(
    ix: usize,
    id: &MessageId,
    action: MessageAction,
    active: bool,
    colors: &themes::ThemeColors,
    l: &i18n::Localizer,
    cx: &Context<Timeline<S>>,
) -> AnyElement {
    let this = cx.entity().downgrade();
    let target = id.clone();
    let label: SharedString = action.label(l).into();
    crate::controls::icon_button_styled(
        (
            "timeline-hover-action",
            ix.wrapping_mul(32).wrapping_add(action.ordinal()),
        ),
        action.icon(),
        label.clone(),
        crate::controls::IconButtonSize::Large,
        None,
        active,
        colors,
        move |window, cx| {
            this.update(cx, |t, cx| t.run_action(action, target.clone(), window, cx))
                .ok();
            cx.stop_propagation();
        },
    )
    .role(gpui::Role::Button)
    .aria_label(label)
    .debug_selector(move || format!("message-hover-{action:?}"))
    .into_any_element()
}

/// Who adds the entries of a message's plugins group: the previewer's
/// name for its two entries, each plugin action's plugin and title.
struct PluginEntries {
    preview: Option<SharedString>,
    issue: Option<SharedString>,
    actions: Vec<crate::message_actions::PluginMenuAction>,
    shortcuts: Vec<domain::AppShortcut>,
}

impl PluginEntries {
    /// The plugin's name and, for a plugin action, its title.
    fn entry(&self, a: MessageAction) -> (Option<SharedString>, Option<SharedString>) {
        match a {
            MessageAction::PreviewLinks => (self.preview.clone(), None),
            MessageAction::CreateIssue => (self.issue.clone(), None),
            MessageAction::Plugin(ix) => {
                self.actions.get(usize::from(ix)).map_or((None, None), |p| {
                    (Some(p.plugin.clone()), Some(p.label.clone()))
                })
            }
            MessageAction::AppShortcut(ix) => {
                self.shortcuts
                    .get(usize::from(ix))
                    .map_or((None, None), |p| {
                        (
                            Some(SharedString::from(p.app_name.to_string())),
                            Some(SharedString::from(p.name.to_string())),
                        )
                    })
            }
            _ => (None, None),
        }
    }
}

/// The keys the keymap binds to the action on the timeline ("⌘⇧T"), if any.
/// Remind me and Open in new window have no timeline binding of their own.
fn action_shortcut(
    action: MessageAction,
    window: &Window,
    focus: &FocusHandle,
    os: gpui::OperatingSystem,
) -> Option<SharedString> {
    let bindings = match action {
        MessageAction::ReplyInThread => window.bindings_for_action_in(&OpenThread, focus),
        MessageAction::AddReaction => window.bindings_for_action_in(&AddReaction, focus),
        MessageAction::Save | MessageAction::RemoveSaved => {
            window.bindings_for_action_in(&ToggleSaved, focus)
        }
        MessageAction::Pin | MessageAction::Unpin => {
            window.bindings_for_action_in(&TogglePin, focus)
        }
        MessageAction::CopyLink => window.bindings_for_action_in(&CopyLink, focus),
        MessageAction::MarkUnread => window.bindings_for_action_in(&MarkUnread, focus),
        MessageAction::Edit => window.bindings_for_action_in(&EditMessage, focus),
        MessageAction::Delete => window.bindings_for_action_in(&DeleteMessage, focus),
        MessageAction::RemindMe
        | MessageAction::Forward
        | MessageAction::OpenInNewWindow
        | MessageAction::PreviewLinks
        | MessageAction::CreateIssue
        | MessageAction::Plugin(_)
        | MessageAction::AppShortcut(_)
        | MessageAction::DeleteFile(_) => {
            return None;
        }
    };
    let binding = bindings.last()?;
    let keys: Vec<String> = binding.keystrokes().iter().map(|k| k.unparse(os)).collect();
    Some(keys.join(" ").into())
}

impl<S: TimelineSource + 'static> Focusable for Timeline<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: TimelineSource + 'static> Timeline<S> {
    /// The intro's name, line and peer for View profile. A channel shows the
    /// start of its history only when `channels` is set (its empty pane, not
    /// the top of a long one); a direct message or group always does.
    fn intro_subject(&self, channels: bool, cx: &App) -> Option<IntroSubject> {
        let s = self.src(cx);
        let c = s.conversation(&self.conversation)?;
        let channel = match c.kind {
            domain::ConversationKind::Channel => Some(false),
            domain::ConversationKind::PrivateChannel => Some(true),
            _ => None,
        };
        if channel.is_some() && !channels {
            return None;
        }
        let l = i18n::gpui::localizer(cx);
        let intro = domain::timeline::intro_text(s.workspace_state(), c, &l);
        if let Some(private) = channel {
            return Some(IntroSubject {
                name: intro.title,
                line: intro.line,
                peer: None,
                channel: Some(private),
            });
        }
        let (name, line) = (intro.title, intro.line);
        let own = c.peer.is_some() && c.peer.as_ref() == s.self_user();
        let peer = c.peer.clone().filter(|_| !own);
        Some(IntroSubject {
            name,
            line,
            peer,
            channel: None,
        })
    }

    /// The "Jump to a date" menu hanging under a day divider: Yesterday, Last
    /// week, Last month, then a month calendar whose days after today do
    /// nothing. Built only for the one divider whose menu is open.
    fn render_date_menu(
        &self,
        theme: &themes::Theme,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.date_menu.as_ref()?.view;
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let today = timeline_dividers::local_day(crate::now_secs(cx), &self.tz)?;
        let hover = colors.element_hover;
        let quick = timeline_dividers::quick_dates(today);
        let mut rows = div().flex().flex_col().px(themes::metrics::SPACE_2);
        let items: [(&'static str, String, jiff::civil::Date); 3] = [
            (
                "timeline-date-yesterday",
                t!(l, "timeline-jump-yesterday").into_owned(),
                quick[0],
            ),
            (
                "timeline-date-last-week",
                t!(l, "timeline-jump-last-week").into_owned(),
                quick[1],
            ),
            (
                "timeline-date-last-month",
                t!(l, "timeline-jump-last-month").into_owned(),
                quick[2],
            ),
        ];
        for (n, (id, label, date)) in items.into_iter().enumerate() {
            let item = div()
                .id(id)
                .debug_selector(move || id.to_string())
                .role(gpui::Role::MenuItem)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .h(themes::metrics::LAYOUT_MENU_ROW_LG)
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::RADIUS_SM)
                .cursor_pointer()
                .focus_visible(crate::controls::focus_style(colors))
                .hover(move |d| d.bg(hover))
                .child(label);
            let item = if n == 0 {
                item.track_focus(&self.date_first)
            } else {
                item.tab_stop(true).focusable()
            };
            rows = rows.child(crate::controls::on_activate(
                item,
                cx,
                move |this, _, cx| {
                    this.jump_date(date, cx);
                },
            ));
        }
        let nav = |id: &'static str,
                   icon: crate::icon::IconName,
                   label: String,
                   delta: i8,
                   cx: &mut Context<Self>| {
            crate::controls::on_activate(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                    .rounded(themes::metrics::RADIUS_SM)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .hover(move |d| d.bg(hover))
                    .child(
                        crate::icon::Icon::new(icon)
                            .size(themes::metrics::ICON_SIZE_SM)
                            .color(tokens.text_subtle),
                    ),
                cx,
                move |this, _, cx| this.shift_date_month(delta, cx),
            )
        };
        let heading = t!(
            l,
            "send-later-month",
            month = crate::datetime_picker::month_name(view.1, l),
            year = view.0.to_string()
        )
        .into_owned();
        let menu = div()
            .id("timeline-date-menu")
            .debug_selector(|| "timeline-date-menu".into())
            .role(gpui::Role::Menu)
            .aria_label(t!(l, "timeline-jump-date").into_owned())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if let Some(m) = &this.date_menu {
                    this.date_menu_just_closed.closed(m.ix_ts.clone());
                }
                this.close_date_menu(window, cx)
            }))
            .occlude()
            .w(themes::metrics::LAYOUT_POPOVER_SEND_LATER)
            .py(themes::metrics::SPACE_2)
            .flex()
            .flex_col()
            .rounded(themes::metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .text_size(themes::metrics::FONT_SIZE_SM)
            .shadow_lg()
            .child(rows)
            .child(
                div()
                    .h(gpui::px(1.0))
                    .mx(themes::metrics::SPACE_4)
                    .my(themes::metrics::SPACE_2)
                    .bg(colors.border),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(themes::metrics::SPACE_4)
                    .pb(themes::metrics::SPACE_2)
                    .child(nav(
                        "timeline-date-prev-month",
                        crate::icon::IconName::ChevLeft,
                        t!(l, "send-later-prev-month").into_owned(),
                        -1,
                        cx,
                    ))
                    .child(
                        div()
                            .debug_selector(|| "timeline-date-month".into())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_center()
                            .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                            .child(heading),
                    )
                    .child(nav(
                        "timeline-date-next-month",
                        crate::icon::IconName::ChevRight,
                        t!(l, "send-later-next-month").into_owned(),
                        1,
                        cx,
                    )),
            )
            .child(crate::datetime_picker::weekday_head(
                "timeline-date",
                &tokens,
                l,
            ))
            .child(crate::datetime_picker::calendar_grid(
                "timeline-date",
                view,
                None,
                today,
                Some(today),
                colors,
                &tokens,
                cx,
                |this: &mut Self, date, cx| {
                    this.jump_date(date, cx);
                },
            ));
        // Under the pill; with no room below it flips above (never over it).
        // The menu hangs from the pill's bottom-left corner, so the pill is
        // the box of its height just above, in local coordinates: no
        // measuring, the same place on every frame.
        let pill = gpui::Bounds {
            origin: gpui::point(themes::metrics::SPACE_0, -timeline_dividers::PILL_HEIGHT),
            size: gpui::size(themes::metrics::SPACE_0, timeline_dividers::PILL_HEIGHT),
        };
        let at = gpui::anchored()
            .position_mode(gpui::AnchoredPositionMode::Local)
            .anchor(gpui::Anchor::TopLeft)
            .attach(pill, gpui::Anchor::BottomLeft)
            .offset(gpui::point(
                themes::metrics::SPACE_0,
                themes::metrics::SPACE_2,
            ))
            .snap_to_window_with_margin(themes::metrics::SPACE_2);
        Some(
            gpui::deferred(at.child(menu))
                .beyond_window()
                .into_any_element(),
        )
    }

    /// The start of a direct message or group: avatar, name, a line, and View
    /// profile (a direct message) and Share a file (while signed in). A channel
    /// instead shows the state board's tile, heading and three suggestion cards.
    fn render_intro(&self, channels: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let subject = self.intro_subject(channels, cx)?;
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        if let Some(private) = subject.channel {
            return Some(self.render_channel_intro(&subject, private, &theme, cx));
        }
        let IntroSubject {
            name, line, peer, ..
        } = subject;
        let picture = peer
            .as_ref()
            .and_then(|u| self.src(cx).member(u))
            .and_then(|m| {
                m.avatar_for(themes::metrics::LAYOUT_AVATAR_LG.as_f32())
                    .cloned()
            });
        // A group shows the others' avatars stacked and how many people it
        // holds (board DirectMessages: "3 people and you").
        let group: Option<Vec<(SharedString, Option<domain::ImageRef>)>> = {
            let s = self.src(cx);
            s.conversation(&self.conversation)
                .filter(|c| c.kind == domain::ConversationKind::Group)
                .map(|c| {
                    let me = s.self_user().cloned();
                    c.member_ids
                        .iter()
                        .filter(|u| Some(*u) != me.as_ref())
                        .map(|u| match s.member(u) {
                            Some(m) => (
                                crate::message_row::author_name(
                                    Some(m),
                                    &i18n::gpui::localizer(cx),
                                ),
                                m.avatar_for(themes::metrics::LAYOUT_AVATAR_MD.as_f32())
                                    .cloned(),
                            ),
                            None => (SharedString::from(u.0.to_string()), None),
                        })
                        .collect()
                })
                .filter(|others: &Vec<_>| !others.is_empty())
        };
        let expired = self.src(cx).session_expired();
        let l = i18n::gpui::localizer(cx);
        let button = |id: &'static str, label: String| {
            crate::controls::no_focus_on_click(
                crate::controls::button_small(
                    id,
                    label,
                    crate::controls::ButtonKind::Secondary,
                    &colors,
                )
                .debug_selector(move || id.to_string()),
            )
        };
        let mut buttons = div()
            .flex()
            .gap(themes::metrics::SPACE_4)
            .mt(themes::metrics::SPACE_5);
        if let Some(user) = peer {
            buttons = buttons.child(crate::controls::on_activate(
                button(
                    "timeline-intro-profile",
                    domain::timeline::IntroAction::Profile
                        .label(&l)
                        .into_owned(),
                ),
                cx,
                move |this, _, cx| {
                    let u = user.clone();
                    this.session.update(cx, |s, cx| s.open_profile(u, cx));
                },
            ));
        }
        if !expired {
            buttons = buttons.child(crate::controls::on_activate(
                button(
                    "timeline-intro-share",
                    domain::timeline::IntroAction::Share.label(&l).into_owned(),
                ),
                cx,
                |this, _, cx| this.attach(cx),
            ));
        }
        Some(
            div()
                .debug_selector(|| "timeline-intro".into())
                .flex()
                .flex_col()
                .items_start()
                .px(themes::metrics::SPACE_7)
                .pt(themes::metrics::SPACE_8)
                .pb(themes::metrics::SPACE_8)
                .child(match &group {
                    Some(others) => {
                        let mut stack = div()
                            .debug_selector(|| "timeline-intro-group".into())
                            .flex();
                        for (ix, (who, pic)) in others.iter().take(3).enumerate() {
                            stack = stack.child(
                                div()
                                    .when(ix > 0, |d| d.ml(-themes::metrics::SPACE_3))
                                    .rounded(themes::metrics::RADIUS_AVATAR)
                                    .border_2()
                                    .border_color(colors.editor_background)
                                    .child(crate::message_row::avatar_sized(
                                        who,
                                        &theme,
                                        themes::metrics::LAYOUT_AVATAR_MD,
                                        pic.as_ref(),
                                    )),
                            );
                        }
                        stack.into_any_element()
                    }
                    None => crate::message_row::avatar_sized(
                        &name,
                        &theme,
                        themes::metrics::LAYOUT_AVATAR_LG,
                        picture.as_ref(),
                    )
                    .into_any_element(),
                })
                .child(
                    div()
                        .mt(themes::metrics::SPACE_5)
                        .text_size(themes::metrics::FONT_SIZE_2XL)
                        .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                        .text_color(colors.text)
                        .child(name),
                )
                .children(group.as_ref().map(|others| {
                    div()
                        .debug_selector(|| "timeline-intro-group-count".into())
                        .mt(themes::metrics::SPACE_1)
                        .text_size(themes::metrics::FONT_SIZE_SM)
                        .text_color(colors.text_muted)
                        .child(domain::timeline::group_intro_count(others.len(), &l).into_owned())
                }))
                .child(
                    div()
                        .mt(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::FONT_SIZE_SM)
                        .text_color(colors.text_muted)
                        .child(line),
                )
                .child(buttons)
                .into_any_element(),
        )
    }

    /// The empty channel's intro (board States, "Empty channel"): a soft tile,
    /// the channel's name as a heading, a line, and the suggestions the host
    /// can run (Add people, Set a topic) plus Share a file.
    fn render_channel_intro(
        &self,
        subject: &IntroSubject,
        private: bool,
        theme: &themes::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let expired = self.src(cx).session_expired();
        let hover = colors.element_hover;
        let card = |id: &'static str,
                    icon: crate::icon::IconName,
                    ground: gpui::Hsla,
                    tint: gpui::Hsla,
                    label: String| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .flex_1()
                .min_w_0()
                .p(themes::metrics::SPACE_5)
                .rounded(themes::metrics::RADIUS_LG)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface_background)
                .text_size(themes::metrics::FONT_SIZE_SM)
                .text_color(colors.text)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .hover(move |d| d.bg(hover))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(themes::metrics::LAYOUT_SUGGESTION_TILE)
                        .rounded(themes::metrics::RADIUS_MD)
                        .bg(ground)
                        .child(
                            crate::icon::Icon::new(icon)
                                .size(themes::metrics::ICON_SIZE_LG)
                                .color(tint),
                        ),
                )
                .child(div().min_w_0().child(label))
        };
        let mut cards = div()
            .flex()
            .w_full()
            .gap(themes::metrics::SPACE_5)
            .text_size(themes::metrics::FONT_SIZE_SM);
        let mut any = false;
        if !expired {
            if let Some(action) = self.channel_intro.add_people.clone() {
                cards = cards.child(crate::controls::on_activate_app(
                    card(
                        "timeline-intro-add-people",
                        crate::icon::IconName::Users,
                        tokens.signal_soft,
                        tokens.signal_text,
                        domain::timeline::IntroAction::AddPeople
                            .label(&l)
                            .into_owned(),
                    ),
                    move |window, cx| action(window, cx),
                ));
            }
            if let Some(action) = self.channel_intro.set_topic.clone() {
                cards = cards.child(crate::controls::on_activate_app(
                    card(
                        "timeline-intro-set-topic",
                        crate::icon::IconName::Pencil,
                        tokens.info_soft,
                        tokens.info,
                        domain::timeline::IntroAction::SetTopic
                            .label(&l)
                            .into_owned(),
                    ),
                    move |window, cx| action(window, cx),
                ));
            }
            any = true;
            cards = cards.child(crate::controls::on_activate(
                card(
                    "timeline-intro-share",
                    crate::icon::IconName::Upload,
                    tokens.success_soft,
                    theme.status().success,
                    domain::timeline::IntroAction::Share.label(&l).into_owned(),
                ),
                cx,
                |this, _, cx| this.attach(cx),
            ));
        }
        let mut col = div()
            .debug_selector(|| "timeline-intro".into())
            .flex()
            .flex_col()
            .items_start()
            .gap(themes::metrics::SPACE_5)
            .px(themes::metrics::SPACE_8)
            .py(themes::metrics::SPACE_8)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(themes::metrics::LAYOUT_EMPTY_TILE)
                    .rounded(themes::metrics::RADIUS_TILE)
                    .bg(colors.accent_soft)
                    .child(
                        crate::icon::Icon::new(if private {
                            crate::icon::IconName::Lock
                        } else {
                            crate::icon::IconName::Hash
                        })
                        .size(themes::metrics::ICON_SIZE_2XL)
                        .color(tokens.accent_soft_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(themes::metrics::SPACE_2)
                    .child(
                        div()
                            .id("timeline-intro-heading")
                            .role(gpui::Role::Heading)
                            .text_size(themes::metrics::FONT_SIZE_2XL)
                            .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                            .text_color(colors.text)
                            .child(subject.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(themes::metrics::FONT_SIZE_SM)
                            .text_color(colors.text_muted)
                            .child(subject.line.clone()),
                    ),
            );
        if any {
            col = col.child(cards);
        }
        col.into_any_element()
    }

    /// File failures and attach refusals, under the list.
    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let error = cx.theme().status().error;
        let l = i18n::gpui::localizer(cx);
        let notice = self.src(cx).file_notice();
        // In flow under the list (not an overlay) so it never covers the last row.
        let mut col = div()
            .debug_selector(|| "timeline-footer".into())
            .w_full()
            .flex_none()
            .px_3()
            .text_xs();
        if let Some(n) = self.upload_notice(&l) {
            col = col.child(div().text_color(error).child(n));
        }
        if let Some(FileNotice::Error(e)) = notice {
            col = col.child(
                div()
                    .flex()
                    .gap_3()
                    .text_color(error)
                    .child(l.text(&e).into_owned())
                    .child(
                        div()
                            .id("file-notice-dismiss")
                            .child(t!(l, "file-dismiss").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session.update(cx, |s, cx| s.dismiss_file_notice(cx))
                            })),
                    ),
            );
        }
        col
    }
}

impl<S: TimelineSource + 'static> Render for Timeline<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.activation.is_none() {
            self.window_active = window.is_window_active();
            self.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                if !this.window_active {
                    for c in this.clips.values_mut() {
                        c.window_inactive();
                    }
                }
                this.report_focus(cx);
            }));
            self.schedule_focus_report(cx);
        }
        // Scrolling back to the bottom re-engages the tail while laying out
        // this frame, so look again once it is done.
        if !self.list.is_following_tail() {
            self.schedule_focus_report(cx);
        }
        if std::mem::take(&mut self.refocus) {
            window.focus(&self.focus, cx);
        }
        self.rendered = 0;
        self.renders += 1;
        self.sweep_clips();
        // The board's timeline ground is `bg.app`: the header and tabs keep the
        // surface, so the two planes read apart (Main board).
        let app_bg = cx.theme().colors().background;
        let detached = self.is_detached(cx).then(|| self.pill_element(window, cx));
        // History arrived and holds nothing: say so, instead of a blank pane
        // (a direct message or group shows its intro). Still loading, the pane
        // stays blank.
        let loaded_empty = self
            .src(cx)
            .window(&self.conversation)
            .is_some_and(|w| w.is_loaded() && w.is_empty() && !w.has_more_before());
        let empty_intro = if loaded_empty {
            self.render_intro(true, cx)
        } else {
            None
        };
        let empty = (empty_intro.is_none()
            && self
                .src(cx)
                .window(&self.conversation)
                .is_some_and(|w| w.is_loaded() && w.is_empty()))
        .then(|| {
            let l = i18n::gpui::localizer(cx);
            (
                domain::timeline::empty_text(&l).into_owned(),
                cx.theme().colors().text_muted,
            )
        });
        // The first page is still in flight (a skeleton) or failed (Retry);
        // either way the pane says so instead of staying blank.
        let first_page_pending = {
            let src = self.src(cx);
            src.window(&self.conversation)
                .is_none_or(|w| !w.is_loaded() && w.is_empty())
        };
        let pending = first_page_pending.then(|| {
            let failed = self.src(cx).history_failed(&self.conversation);
            let l = i18n::gpui::localizer(cx);
            if failed {
                let conv = self.conversation.clone();
                crate::load_state::load_error(
                    "timeline-load-error",
                    "timeline-retry",
                    domain::timeline::load_error_title(&l).into_owned(),
                    domain::timeline::load_error_hint(&l).into_owned(),
                    domain::timeline::retry_text(&l).into_owned(),
                    cx,
                    move |this: &mut Self, _, cx| {
                        let c = conv.clone();
                        this.session.update(cx, |s, cx| s.retry_history(c, cx));
                    },
                )
            } else {
                crate::load_state::skeleton(
                    "timeline-loading",
                    3,
                    domain::timeline::loading_text(&l).into_owned(),
                    cx,
                )
                .into_any_element()
            }
        });
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            // Runs before the menu's press-outside: a stale "just closed"
            // never stops a later press on More.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.menu_just_closed.clear();
                this.date_menu_just_closed.clear();
            }))
            .on_action(cx.listener(Self::open_actions))
            .on_action(cx.listener(Self::edit_message))
            .on_action(cx.listener(Self::delete_message))
            .on_action(cx.listener(Self::add_reaction))
            .on_action(cx.listener(Self::open_thread_action))
            .on_action(cx.listener(Self::mark_unread_action))
            .on_action(cx.listener(Self::jump_to_latest_action))
            .on_action(cx.listener(Self::toggle_pin_action))
            .on_action(cx.listener(Self::toggle_saved_action))
            .on_action(cx.listener(Self::copy_link_action))
            // Escape closes the message actions menu (a focused menu row
            // bubbles here); nothing else in the timeline takes it.
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && this.menu.is_some() {
                    this.close_menu(window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.key == "escape" && this.date_menu.is_some() {
                    this.close_date_menu(window, cx);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(app_bg)
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.drop_paths(paths.paths().to_vec(), cx)
            }))
            .child(
                div()
                    .id("timeline-list")
                    .role(gpui::Role::List)
                    .debug_selector(|| "timeline-list".into())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(list(self.list.clone(), cx.processor(Self::render_item)).size_full())
                    .when_some(pending, |d, el| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .bg(app_bg)
                                .child(el),
                        )
                    })
                    .when_some(empty_intro, |d, intro| {
                        d.child(div().absolute().bottom_0().left_0().w_full().child(intro))
                    })
                    .when_some(empty, |d, (text, color)| {
                        d.child(
                            div()
                                .debug_selector(|| "timeline-empty".into())
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(color)
                                .child(text),
                        )
                    }),
            )
            .children(detached)
            .child(self.render_footer(cx))
            .when_some(self.picker.clone(), |d, p| {
                // Over the toasts docked below the timeline.
                d.child(gpui::deferred(
                    div().absolute().bottom_4().right_4().child(p),
                ))
            })
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    fn ids(ts: &[&str]) -> Vec<MessageId> {
        ts.iter()
            .map(|t| MessageId {
                conversation: ConversationId("c".into()),
                ts: MessageTs((*t).into()),
            })
            .collect()
    }

    #[test]
    fn a_confirmed_send_updates_its_row_in_place() {
        let c = |t: &str| {
            let cm = domain::ClientMsgId("k".into());
            let mut m = Message::new(
                MessageId {
                    conversation: ConversationId("c".into()),
                    ts: MessageTs(t.into()),
                },
                None,
                "x".into(),
            );
            m.client_msg_id = Some(cm);
            m
        };
        let keys = |m: &Message| vec![row_key(m)];
        // Only row: the ts changes, the key does not, so no reset or splice.
        assert_eq!(
            id_splices(&keys(&c("1.000001")), &keys(&c("2.000001"))),
            IdOps::Same
        );
    }

    #[test]
    fn unchanged_window_is_a_no_op() {
        assert_eq!(
            id_splices(&ids(&["1", "2"]), &ids(&["1", "2"])),
            IdOps::Same
        );
    }

    #[test]
    fn prepend_and_append_keep_scroll() {
        assert_eq!(
            id_splices(&ids(&["2", "3"]), &ids(&["0", "1", "2", "3", "4"])),
            IdOps::Splice(vec![(0..0, 2), (4..4, 1)])
        );
    }

    #[test]
    fn mid_window_delete_splices_the_removed_row() {
        assert_eq!(
            id_splices(&ids(&["1", "2", "3", "4"]), &ids(&["1", "3", "4"])),
            IdOps::Splice(vec![(1..2, 0)])
        );
    }

    #[test]
    fn top_trim_with_append_splices_instead_of_resetting() {
        assert_eq!(
            id_splices(&ids(&["1", "2", "3"]), &ids(&["2", "3", "4"])),
            IdOps::Splice(vec![(0..1, 0), (2..2, 1)])
        );
    }

    #[test]
    fn unrelated_windows_reset() {
        assert_eq!(
            id_splices(&ids(&["1", "2"]), &ids(&["8", "9"])),
            IdOps::Reset
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message replaced without an edit stamp (same id, same text length,
    /// or only a new extension) is laid out again.
    #[test]
    fn the_window_signature_follows_replaced_text_and_ext() {
        let m = domain::test_support::msg("C1", "1000.000001", "one");
        let sig = window_signature(std::slice::from_ref(&m));
        let clone = m.clone();
        assert_eq!(
            sig,
            window_signature(std::slice::from_ref(&clone)),
            "a clone is the same"
        );

        let mut text = m.clone();
        text.text = "two".into();
        assert_ne!(sig, window_signature(&[text]));

        let mut ext = m.clone();
        ext.ext = domain::ProviderExt::new(7_u32);
        assert_ne!(sig, window_signature(&[ext]));
    }

    #[test]
    fn a_mentioned_message_is_tinted_unless_selected() {
        let tint = 7_u8;
        assert_eq!(mention_tint(true, false, tint), Some(tint));
        assert_eq!(mention_tint(true, true, tint), None);
        assert_eq!(mention_tint(false, false, tint), None);
    }
}
