//! Named `FakeProvider` scenarios: the data behind every visual baseline and
//! end-to-end script. Building one needs no GPUI context. The names are the
//! baseline names, so they are stable, unique and snake_case.

use std::sync::Arc;

use crate::source::RichExt;
use client_plugin_view::{
    BadgeBlock, ButtonBlock, ButtonLook, CalloutBlock, CodeBlock, DiffBlock, DiffHunk, DiffLine,
    DiffLineKind, DiffNote, HeaderAction, HeaderSpec, ImageBlock, MenuItem, Node as ViewNode,
    NodeKind as ViewNodeKind, Span as ViewSpan, SplitBlock, Tone, TreeBlock, TreeEntry, ViewTree,
};
use domain::test_support::{FakeProvider, cid, cmid, conv, member, mid, ts, uid};
use domain::{
    Block, ConversationId, ConversationKind, CustomEmoji, DeliveryState, EmojiRef, FileId,
    FileKind, FileRef, ImageRef, Inline, Message, MessageTs, ProviderExt, Reaction, RemoteUrl,
    RichText, Style,
};

/// A banner shown above the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Banner {
    SessionExpired,
    /// The expired strip of a workspace that shows no cached messages.
    SessionExpiredUncached,
    /// The error strip of a failed start, with Retry.
    StartFailed,
    /// The "session ends soon" strip (states-045).
    SessionExpiring,
    /// The offline strip with Retry now.
    Offline,
    ConfigError,
    /// The incoming-live_call banner (Join and Decline).
    IncomingLiveCall,
}

/// An unsent composer draft.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    /// Picked mentions and custom emoji, as atomic spans of `text`.
    pub spans: Vec<domain::ComposedSpan>,
    /// The draft edits an existing message instead of composing a new one.
    pub editing: bool,
    /// Bytes of `text` selected, with the composer focused.
    pub select: Option<std::ops::Range<usize>>,
    /// `text` is marker text (`*bold*`, `> quote`): load it as live styles, markers hidden.
    pub markup: bool,
    /// With `markup`: bytes of the styled (marker-free) text to underline, which markup
    /// cannot express.
    pub underline: Option<std::ops::Range<usize>>,
    /// Text an input method is still composing after `text` (underlined), composer focused.
    pub composing: Option<String>,
    /// The text arrives as typing, so `@`, `#` and `:` pickers open on it.
    pub typed: bool,
    /// The link editor is open on the selection.
    pub link_prompt: bool,
    /// The address typed in the open link editor's URL field.
    pub link_url: Option<String>,
    /// The message input has the focus (the link card shows only then).
    pub focus_input: bool,
    /// The Send later menu is open over the text.
    pub send_later: Option<SendLaterStage>,
    /// The emoji picker of the composer's emoji button is open.
    pub emoji_picker: bool,
    /// With `emoji_picker`: open it on the Custom tab.
    pub emoji_picker_custom: bool,
    /// The GIF picker is open over the composer, driven by this scripted source.
    pub gif_picker: Option<GifPickerOpen>,
    /// This long text was just pasted: the snippet offer is open on it.
    pub snippet_paste: Option<String>,
    /// With `snippet_paste`, its language list is open too.
    pub snippet_languages: bool,
    /// The language list of the first code block is open, filtered by this.
    pub code_language_search: Option<&'static str>,
    /// The composer has a clip recorder backend, staged in this state.
    pub clip: Option<ClipStage>,
    /// A plugin's pre-send check found these in the draft: the strip shows.
    pub presend: Vec<components::presend::PresendFinding>,
    /// Slash commands the installed plugins add (the menu lists them).
    pub plugin_slash: Vec<components::slash_menu::PluginSlash>,
    /// Slash commands apps of the workspace answer (the menu lists them).
    pub app_commands: Vec<domain::AppCommand>,
    /// A plugin slash command left this note above the composer: the plugin
    /// name and its tree.
    pub plugin_note: Option<(String, Arc<ViewTree>)>,
    /// The draft is out in this editor (pinned as `$VISUAL`; it never
    /// runs): the "Editing in" banner shows over a read-only composer.
    pub external_editor: Option<&'static str>,
}

/// How far the composer's clip recorder is staged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipStage {
    /// Only the record button: a backend is installed.
    Button,
    /// Recording at 0:37 with the board's waveform.
    Recording,
    /// A recorded clip in review.
    Review,
    /// Microphone access was refused.
    Denied,
    /// Recording the camera, with the Audio / Camera / Screen choice.
    Kinds,
    /// Screen recording access was refused.
    DeniedScreen,
}

/// A GIF picker open over the composer: the source's tabs and its first page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GifPickerOpen {
    pub tabs: Vec<components::gif_picker::GifTab>,
    /// What the trending load answers (the set-up card ignores it).
    pub page: components::gif_picker::GifPage,
    /// The load never answers: the picker stays on its loading frame.
    pub loading: bool,
}

/// How far the Send later flow is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendLaterStage {
    /// The presets and "Custom...".
    Menu,
    /// The custom fields, filled with a time that has passed.
    CustomPast,
}

/// Scheduled messages, and the Scheduled view beside the timeline.
#[derive(Debug, Clone, Default)]
pub struct Scheduled {
    pub server: Vec<domain::ScheduledMessage>,
    pub local: Vec<domain::LocalSchedule>,
    /// The Scheduled view is open in the right column.
    pub view: bool,
    /// Open the inline editor of this provider-side item.
    pub edit: Option<&'static str>,
    /// With `edit`, open its "Change send time" dialog too.
    pub picker: bool,
}

/// Reminders, and the Reminders view beside the timeline.
#[derive(Debug, Clone, Default)]
pub struct Reminders {
    /// `None` is the loading state.
    pub items: Option<Vec<domain::Reminder>>,
    /// Parla keeps them itself (the provider has none).
    pub local: bool,
    /// The Reminders view is open in the right column.
    pub view: bool,
    /// Open the inline editor of this reminder.
    pub edit: Option<&'static str>,
    /// Open the snooze menu of this reminder.
    pub snooze: Option<&'static str>,
}

/// Saved drafts, and the Drafts view beside the timeline.
#[derive(Debug, Clone, Default)]
pub struct Drafts {
    pub items: Vec<components::DraftItem>,
    /// The Drafts view is open in the right column.
    pub view: bool,
}

/// What a collections scenario opens over the workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CollectionsShow {
    #[default]
    Nothing,
    /// The pins popover under the header.
    Pins,
    /// The Later view in the centre column.
    Later,
    /// The Threads view in the centre column.
    Threads,
}

/// Pins, bookmarks, saved items and the Threads inbox (the provider has them).
#[derive(Debug, Clone, Default)]
pub struct Collections {
    pub pins: Option<Vec<domain::Pin>>,
    pub bookmarks: Option<Vec<domain::Bookmark>>,
    pub saved: Option<domain::Page<domain::SavedItem>>,
    pub inbox: Option<domain::Page<domain::InboxThread>>,
    /// Messages the lists show that the open conversation does not hold.
    pub held: Vec<Message>,
    pub show: CollectionsShow,
    /// The bookmarks bar has its edit form open on this bookmark.
    pub editing_bookmark: Option<domain::BookmarkId>,
    /// The message actions menu is open on this message.
    pub menu: Option<MessageTs>,
    /// The provider manages saved items (tabs and row actions in Later).
    pub saved_manage: bool,
    /// The provider archives saved items (the Archived tab).
    pub saved_archive: bool,
    /// The tab Later shows.
    pub saved_filter: domain::SavedFilter,
}

/// The profile panel (and the status dialog) of a scenario.
#[derive(Debug, Clone)]
pub struct ProfileStage {
    pub profile: domain::Profile,
    /// A direct message with the person exists (the "Message" button).
    pub dm: bool,
    /// The person's do-not-disturb pause ends this many seconds after now.
    pub dnd_secs: Option<i64>,
    pub live_call: bool,
    /// Own presence setting.
    pub presence_setting: Option<domain::PresenceSetting>,
    /// The status dialog is open over the window.
    pub dialog: bool,
    /// The dialog has "Custom..." chosen with a custom value field.
    pub dialog_custom: bool,
    /// The dialog has this preset applied.
    pub dialog_preset: Option<usize>,
    /// The profile failed to load: the panel shows the error and Retry, and
    /// `profile` is not cached.
    pub failed: bool,
    /// How the cover shows the picture (`None`: the default, Fill).
    pub picture_view: Option<components::PictureView>,
    /// The cover's picture view menu is open.
    pub picture_menu: bool,
    /// The provider can edit the own profile and photo (the panel's buttons).
    pub edit: bool,
    /// The profile editor is open over the window (implies `edit`).
    pub editor: bool,
}

/// A cross-workspace view (All unreads, mentions or scheduled) filling the
/// centre column, over the scenario's rail.
#[derive(Clone)]
pub struct Aggregate {
    pub kind: components::AggregateKind,
    pub unreads: Vec<components::UnreadItem>,
    pub mentions: Vec<components::MentionItem>,
    pub scheduled: Vec<components::ScheduledItem>,
    /// "Mark all read" was clicked and waits for its confirmation.
    pub confirm: bool,
    /// Unread previews by conversation.
    pub previews: Vec<(domain::ConversationId, Vec<components::PreviewLine>)>,
    /// Unread messages held by conversation, for the mention-free counts.
    pub counts: Vec<(domain::ConversationId, domain::HeldUnread)>,
    /// Saved items of every workspace, for the Later aside (wide stage).
    pub later: Vec<components::LaterItem>,
    /// Activity feed items of every workspace (the All tab is shown when
    /// there are any).
    pub activity: Vec<components::ActivityRow>,
}

/// State of an upload chip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UploadState {
    /// Attached, waiting for Send.
    Ready,
    /// Being sent, no percentage (the provider reports only done or failed).
    Uploading,
    /// Fraction sent, 0.0 to 1.0.
    Progress(f32),
    Failed,
    Cancelled,
}

/// How far a first page of messages or replies got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoadStage {
    /// Arrived (the default).
    #[default]
    Loaded,
    /// Still in flight.
    Loading,
    /// The request failed.
    Failed,
}

/// One scenario: a scripted provider plus what the UI shows on top of it.
/// A channel admin dialog over the window, in a given state.
#[derive(Clone, Debug)]
pub enum AdminStage {
    /// Create a channel with `name` typed; `error` is the provider's answer.
    Create {
        name: &'static str,
        private: bool,
        error: Option<&'static str>,
    },
    /// The channel browser with these rows.
    Browse(Vec<components::BrowseRow>),
    /// The browser waiting for its first page.
    BrowseLoading,
    /// The browser with no channel for the search.
    BrowseEmpty,
    /// The browser with these rows (more to load), a filter chip on and a sort.
    BrowseFiltered(
        Vec<components::BrowseRow>,
        components::BrowseFilter,
        components::BrowseSort,
    ),
    /// The browser on the Archived chip with these (archived) rows.
    BrowseArchived(Vec<components::BrowseRow>),
    /// The browser after the provider refused the page.
    BrowseError(&'static str),
    /// Edit the open channel: name, topic, description.
    Edit {
        name: &'static str,
        topic: &'static str,
        purpose: &'static str,
    },
    /// Add people: the candidates and the ones ticked.
    Invite {
        title: &'static str,
        people: Vec<components::InviteRow>,
        picked: Vec<usize>,
        /// A line under the title.
        note: Option<&'static str>,
        /// The confirm button's text, instead of the channel invite one.
        submit: Option<&'static str>,
    },
    /// The question an app's destructive control asks, in the app's words.
    AppControl {
        title: &'static str,
        text: &'static str,
        ok: &'static str,
        dismiss: &'static str,
    },
    /// The leave or archive confirm.
    Confirm {
        title: &'static str,
        body: &'static str,
        ok: &'static str,
        /// Archive: the confirm button in the danger colour.
        danger: bool,
        /// The tile beside the title.
        icon: Option<components::icon::IconName>,
        /// What the step removes, with ticked boxes.
        checklist: &'static [&'static str],
        /// Optional rows after the checklist, unticked.
        optional: &'static [&'static str],
        /// A muted line under the title.
        subtitle: Option<&'static str>,
        /// A secondary button left of Cancel.
        extra: Option<&'static str>,
        /// A name to type before the confirm button wakes.
        typed: Option<&'static str>,
    },
}

/// A link preview card the source hands the timeline, keyed by message ts.
#[derive(Clone, Debug)]
pub struct PluginPreview {
    pub ts: String,
    pub view: &'static str,
    pub url: &'static str,
    pub plugin: &'static str,
    pub state: PluginPreviewState,
}

#[derive(Clone, Debug)]
pub enum PluginPreviewState {
    Ready(Arc<ViewTree>),
    Loading,
    Failed(&'static str),
}

/// A plugin view open in the right-hand panel.
#[derive(Clone, Debug)]
pub struct PluginPanel {
    pub view: &'static str,
    pub plugin: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    /// `None`: the plugin has not drawn its first view yet.
    pub tree: Option<Arc<ViewTree>>,
    /// The selected tab of the tree's `tabs` node (its id is `tabs`).
    pub tab: usize,
    /// What the panel's chrome shows besides the tree.
    pub phase: PanelPhase,
}

/// The state of a plugin panel's chrome in a scenario.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelPhase {
    /// The tree only.
    #[default]
    Ready,
    /// No tree yet: the plugin reports a step above the skeleton.
    Loading(&'static str),
    /// The step has lasted past the threshold: "slow to answer" and Cancel.
    Slow(&'static str),
    /// The plugin failed before any tree arrived: the error with Retry.
    Failed,
}

/// Screen sharing in the call window (board ScreenShare).
#[derive(Clone)]
pub struct ShareStage {
    /// The share picker over the window.
    pub picker: Option<components::SharePickerModel>,
    /// What this person shares: the pill at the top of the stage.
    pub sharing: Option<&'static str>,
    /// The viewer's controls over the remote screen.
    pub viewer: bool,
    /// What is shared is a region of a display: the pill offers Change
    /// region (PAR-053).
    pub region: bool,
}

/// Raised hands and reactions in the call window (PAR-092).
#[derive(Clone, Default)]
pub struct GestureStage {
    /// This person's hand is up (the Raise hand control shows pressed).
    pub hand_up: bool,
    /// Tile ids with a hand up.
    pub hands: Vec<&'static str>,
    /// Tile id and reaction shortcode.
    pub reactions: Vec<(&'static str, &'static str)>,
    /// The React popover is open.
    pub react_open: bool,
}

pub struct Scenario {
    pub name: &'static str,
    pub provider: Arc<FakeProvider>,
    /// Show the sign-in screen instead of a workspace.
    pub sign_in: bool,
    /// With `sign_in`: the paste form is open, its first field focused.
    pub sign_in_form: bool,
    /// With `sign_in`: a sign-in ran and failed, so the error shows.
    pub sign_in_error: bool,
    /// With `sign_in`: the provider's page is open, under the browser bar.
    pub sign_in_waiting: bool,
    /// With `sign_in`: the sign-in page is on another host than the typed
    /// address, so the screen names it and asks.
    pub sign_in_other_host: bool,
    /// With `sign_in`: provider strings about 40% longer, for the pseudo-locale goldens.
    pub sign_in_long: bool,
    /// Show the native workspace picker instead of a workspace.
    pub workspace_picker: Option<Vec<components::workspace_picker::WorkspaceChoice>>,
    pub open: Option<ConversationId>,
    /// The window is split in two: this conversation sits right of `open`,
    /// focused.
    pub split: Option<ConversationId>,
    /// With `split`: the focused pane is zoomed, so the other is not drawn.
    pub split_zoomed: bool,
    /// With `split`: a header dragged from the right pane is over the left one.
    pub split_drop: bool,
    /// With `split`: the workspaces the left and right pane headers name.
    pub split_workspaces: Option<[&'static str; 2]>,
    /// With `split`: a pane divider on its way, as drawn part way.
    pub pane_ground: Option<components::pane_ground::PaneGround>,
    pub banner: Option<Banner>,
    /// Root of the open thread panel.
    pub thread: Option<MessageTs>,
    /// The provider can follow threads and the open thread is followed (or not).
    pub followed: Option<bool>,
    /// The open conversation's first history page.
    pub history: LoadStage,
    /// The open thread's replies.
    pub replies: LoadStage,
    /// Message selected in the timeline (as after a click on it).
    pub selected: Option<MessageTs>,
    /// The timeline has the keyboard focus (the selected row shows the Enter
    /// hint).
    pub focus_timeline: bool,
    /// Message under the pointer in the timeline.
    pub hovered: Option<MessageTs>,
    pub draft: Option<Draft>,
    pub uploads: Vec<(String, UploadState)>,
    /// Snippet cards (by file id) shown expanded.
    pub expanded_snippets: Vec<&'static str>,
    /// Images show inline without a click.
    pub images_inline: bool,
    /// Copy buttons showing "Copied" (`components::copy_feedback` keys; a
    /// snippet card's key is its file id).
    pub copied: Vec<&'static str>,
    /// A clip card with its decoder open and paused, showing the controls.
    pub clip: Option<StagedClip>,
    /// The sidebar's "Direct messages" section is expanded.
    pub dms_expanded: bool,
    /// Draw the workspace rail and the conversation header too.
    pub chrome: Option<Chrome>,
    /// The provider can schedule; these items exist (the sidebar shows "Scheduled").
    pub scheduled: Option<Scheduled>,
    /// The sidebar shows "Reminders" and these items exist.
    pub reminders: Option<Reminders>,
    /// Saved drafts (the sidebar shows "Drafts" while any exist).
    pub saved_drafts: Option<Drafts>,
    /// The provider serves custom emoji and the workspace uses them.
    pub custom_emoji_capability: bool,
    /// Sidebar sections the user collapsed.
    pub collapsed: Vec<components::SidebarSection>,
    /// The user's own sidebar sections (`sidebar.sections`).
    pub sidebar_sections: Vec<settings::CustomSection>,
    /// The sidebar is in organise mode.
    pub sidebar_organise: bool,
    /// The sidebar settings popover is open.
    pub sidebar_settings: bool,
    /// The menu of this custom section is open.
    pub section_menu: Option<u32>,
    /// The timeline's "Jump to a date" menu is open on the day divider above
    /// this message.
    pub date_menu: Option<MessageTs>,
    /// The provider has pins, bookmarks, saved items and the Threads inbox.
    pub collections: Option<Collections>,
    /// The search panel is open in the right column.
    pub search: Option<SearchStage>,
    /// The timeline is detached around this message (a jump): scrolled to it,
    /// highlighted, with the "jump to latest" bar.
    pub jump: Option<MessageTs>,
    /// A cross-workspace view replaces the conversation.
    /// Boxed: every scenario is built on the main thread's stack (1 MB on
    /// Windows), so large rarely set fields stay out of the struct.
    pub aggregate: Option<Box<Aggregate>>,
    /// Notification levels and a pause the workspace carries.
    pub notify: Option<NotifyStage>,
    /// Conversations the user starred (Parla's own list).
    pub starred: Vec<ConversationId>,
    /// Conversations whose previews are collapsed (Parla's own list).
    pub previews_collapsed: Vec<ConversationId>,
    /// The profile panel is open in the right column.
    pub profile: Option<ProfileStage>,
    /// Profiles the store already holds (no panel open).
    pub profiles: Vec<domain::Profile>,
    /// The channel details panel is open in the right column on this tab.
    pub details: Option<components::DetailsTab>,
    /// The details panel's member options menu is open for this person.
    pub details_member_menu: Option<domain::UserId>,
    /// A channel admin dialog is open over the window.
    pub admin: Option<AdminStage>,
    /// An app's form dialog is open over the window, with its field errors.
    pub app_form: Option<(domain::Form, FieldErrors)>,
    /// Whether each person on screen is active (the presence dots).
    pub presence: Vec<(domain::UserId, bool)>,
    /// People typing in the open conversation (the line above the composer).
    pub typing: Vec<domain::UserId>,
    /// Live live_calls (the provider has live_calls: bar, sidebar marks, call cards).
    pub live_calls: Vec<domain::LiveCall>,
    /// The running call (the open conversation's live_call): the pill in the
    /// main window, the call bar in the call window.
    pub call: Option<components::CallBarModel>,
    /// This user in the pill's people (with `call`).
    pub call_me: Option<components::CallPerson>,
    /// The pill's panel is open (with `call`).
    pub call_open: bool,
    /// The window is wide enough for the pill's avatars (with `call`); the
    /// default stage is narrow and hides them.
    pub call_wide: bool,
    /// The window at this width and its minimum height, the header with every
    /// button a channel has in the app (with `call`).
    pub call_short: Option<gpui::Pixels>,
    /// The call bar in the conversation instead of the pill, as in the
    /// browser app (with `call`).
    pub call_in_conversation: bool,
    /// The line about your part in a webinar (with `call_in_conversation`).
    pub call_role: Option<components::CallRoleNote>,
    /// The webinar buttons of the call bar.
    pub call_webinar: components::CallBarWebinar,
    /// The webinar's attendee list beside the conversation.
    pub attendees: Option<components::AttendeePanelModel>,
    /// The call window offers Add people (with `call`).
    pub call_invite: bool,
    /// People the call rang who are not in it (ringing, declined), in the
    /// call window's row (with `call`).
    pub call_pending: Vec<components::CallPending>,
    /// The call window's video stage (tiles get a test pattern).
    pub video: Option<components::VideoStageModel>,
    /// Screen sharing over the call window (with `call_window`).
    pub share: Option<ShareStage>,
    /// Raised hands and reactions in the call window (the call has gestures:
    /// Raise hand and React are in the control row).
    pub gestures: Option<GestureStage>,
    /// The region selection overlay with this rect selected, or none yet
    /// (with `StageOptions::region_overlay`; the stage is `REGION_STAGE`
    /// points).
    pub region: Option<components::ShareRect>,
    /// The provider can start live_calls: the header offers LiveCall where none runs.
    pub start_live_call: bool,
    /// The realtime connection is down (unsent messages show "Queued").
    pub offline: bool,
    /// The session expired (the composer is read-only).
    pub expired: bool,
    /// The People directory is open in the right column.
    pub people: Option<PeopleStage>,
    /// A user group's panel is open in the right column.
    pub group: Option<GroupStage>,
    /// The open conversation shows its Files tab instead of the messages.
    pub files_tab: bool,
    /// Show this list as the list viewer window does: the table alone.
    pub list: Option<domain::ListDoc>,
    /// The open conversation has this canvas and shows its Canvas tab instead
    /// of the messages (`canvas_tab`), or only offers the tab (`canvas`).
    pub canvas: Option<domain::Canvas>,
    /// Show the Canvas tab's body (needs `canvas`).
    pub canvas_tab: bool,
    /// The workspace Files page fills the centre column.
    pub files_page: bool,
    /// Cards the plugin renders under messages in the open conversation.
    pub plugin_previews: Vec<PluginPreview>,
    /// Pictures plugins set for their cards (`view:<key>` images), as
    /// `(view, key)`; the stage draws a synthetic sketch for each.
    pub plugin_pictures: Vec<(&'static str, &'static str)>,
    /// A plugin view open beside the timeline.
    pub plugin_panel: Option<PluginPanel>,
    /// The shot is taken after the loading spinner's delay, so it shows the
    /// spinner (a frozen first frame: the simulated clock does not move).
    pub spinner_shown: bool,
}

/// The user group panel of a scenario.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupStage {
    /// The group shown.
    pub id: &'static str,
    /// The members are still being fetched (the spinner).
    pub loading: bool,
}

/// What the People directory shows in a scenario.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PeopleStage {
    /// Typed in its search field.
    pub query: &'static str,
}

/// Notification controls state of a scenario.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotifyStage {
    /// Parla's own levels per conversation (the provider keeps none).
    pub levels: Vec<(ConversationId, domain::ConversationPrefs)>,
    /// Parla's own extras per conversation (thread replies, sound, timed mute).
    pub extras: Vec<(ConversationId, domain::NotifyExtras)>,
    /// The user's own pause ends this many seconds after the scripted now.
    pub paused_for: Option<i64>,
}

/// What the search panel shows in a scenario.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchStage {
    pub query: String,
    pub results: components::SearchResults,
    /// The provider searches on its server (scope tabs).
    pub remote: bool,
    /// The order picked in the sort menu.
    pub sort: domain::SearchSort,
    /// The sort menu is open.
    pub sort_open: bool,
    /// The filter select open under the field (`before:`).
    pub filter_menu: Option<&'static str>,
    /// The provider's server applies every order itself, so the panel does
    /// not note that only the loaded hits are sorted.
    pub server_sorts: bool,
    /// The recent searches listed while the field is blank, newest first.
    pub recent: Vec<String>,
}

/// The rail and header of a workspace scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct Chrome {
    /// The workspace icon on the rail; initials when it is `None`.
    pub icon: Option<ImageRef>,
    /// The rail's entries; one workspace with `icon` when `None`.
    pub rail: Option<Arc<[components::rail::RailItem]>>,
    /// The rail ends with Settings and the signed-in user's avatar.
    pub me: bool,
}

const SELF: &str = "u1";
/// Base of the scripted clock (Unix seconds); every message is relative to it.
const T0: u64 = 1_700_000_000;
const DAY: u64 = 86_400;
/// The scripted "now" (Unix seconds): the day after the last scripted day.
pub const NOW_SECS: u64 = T0 + 2 * DAY + 3_600;

fn at(secs: u64, micros: u32) -> String {
    format!("{secs}.{micros:06}")
}

fn base() -> FakeProvider {
    let p = FakeProvider::new("w1", uid(SELF));
    p.set_workspace_name("Example Workspace");
    p.add_member(member(SELF, "Me"));
    for (id, name) in [
        ("u2", "Ana Reyes"),
        ("u3", "Ben Okafor"),
        ("u4", "Cy Lindqvist"),
    ] {
        p.add_member(member(id, name));
    }
    p
}

fn from(c: &str, t: &str, author: &str, text: &str) -> Message {
    Message::new(mid(c, t), Some(uid(author)), Arc::from(text))
}

fn emoji(shortcode: &str, unicode: &str) -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from(shortcode),
        unicode: Some(Arc::from(unicode)),
        skin_tone: None,
    }
}

fn reaction(shortcode: &str, unicode: &str, users: &[&str]) -> Reaction {
    Reaction {
        emoji: emoji(shortcode, unicode),
        count: users.len() as u32,
        users: users.iter().map(|u| uid(u)).collect(),
        me: users.contains(&SELF),
    }
}

fn file(id: &str, name: &str, mime: &str, size: u64, kind: FileKind) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from(name),
        title: None,
        mime: Arc::from(mime),
        size,
        kind,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn scenario(name: &'static str, provider: FakeProvider) -> Scenario {
    Scenario {
        name,
        provider: Arc::new(provider),
        sign_in: false,
        sign_in_form: false,
        sign_in_error: false,
        sign_in_waiting: false,
        sign_in_other_host: false,
        sign_in_long: false,
        workspace_picker: None,
        open: None,
        banner: None,
        thread: None,
        followed: None,
        history: LoadStage::Loaded,
        replies: LoadStage::Loaded,
        selected: None,
        focus_timeline: false,
        hovered: None,
        draft: None,
        uploads: Vec::new(),
        expanded_snippets: Vec::new(),
        images_inline: false,
        copied: Vec::new(),
        clip: None,
        dms_expanded: false,
        chrome: None,
        scheduled: None,
        reminders: None,
        saved_drafts: None,
        custom_emoji_capability: false,
        collapsed: Vec::new(),
        sidebar_sections: Vec::new(),
        sidebar_organise: false,
        sidebar_settings: false,
        section_menu: None,
        date_menu: None,
        split: None,
        split_workspaces: None,
        split_zoomed: false,
        split_drop: false,
        pane_ground: None,
        collections: None,
        search: None,
        jump: None,
        aggregate: None,
        notify: None,
        starred: Vec::new(),
        previews_collapsed: Vec::new(),
        profile: None,
        profiles: Vec::new(),
        details: None,
        details_member_menu: None,
        admin: None,
        app_form: None,
        presence: Vec::new(),
        typing: Vec::new(),
        live_calls: Vec::new(),
        call: None,
        call_me: None,
        call_open: false,
        call_wide: false,
        call_short: None,
        call_in_conversation: false,
        call_role: None,
        call_webinar: Default::default(),
        attendees: None,
        call_invite: false,
        call_pending: Vec::new(),
        video: None,
        share: None,
        gestures: None,
        region: None,
        start_live_call: false,
        offline: false,
        expired: false,
        people: None,
        group: None,
        files_tab: false,
        list: None,
        canvas: None,
        canvas_tab: false,
        files_page: false,
        plugin_previews: Vec::new(),
        plugin_pictures: Vec::new(),
        plugin_panel: None,
        spinner_shown: false,
    }
}

/// `(block id, message)` per field of a form.
pub type FieldErrors = Vec<(Arc<str>, Arc<str>)>;

/// A workspace with `#general` open and the given messages in it.
fn general(name: &'static str, messages: Vec<Message>) -> Scenario {
    general_as(name, conv("C1", "general"), messages)
}

/// [`general`] with its channel as given (`C1`).
fn general_as(
    name: &'static str,
    channel: domain::Conversation,
    messages: Vec<Message>,
) -> Scenario {
    let p = base();
    p.add_conversation(channel);
    p.add_messages(&cid("C1"), messages);
    let mut s = scenario(name, p);
    s.open = Some(cid("C1"));
    s
}

/// An app message with a primary and a danger button, a select, an overflow
/// menu and a date picker, drawn live (the provider has interactive controls).
fn app_controls() -> Scenario {
    let caps = domain::Capabilities {
        interactive_controls: true,
        app_shortcuts: true,
        ..domain::ChatProvider::capabilities(&base()).clone()
    };
    let p = base().with_capabilities(caps);
    p.add_conversation(conv("C1", "general"));
    let action = |id: &str| {
        Some(Arc::new(domain::ControlRef {
            action_id: id.into(),
            block_id: "b1".into(),
            payload: "{}".into(),
            container: "m".into(),
        }))
    };
    let control =
        |label: &str, kind: domain::ControlKind, style: domain::ControlStyle, id: &str| {
            domain::Control {
                style,
                action: action(id),
                ..domain::Control::inert(label, kind)
            }
        };
    let mut select = control(
        "Priority",
        domain::ControlKind::Select,
        domain::ControlStyle::Default,
        "prio",
    );
    select.options = vec![
        domain::ControlOption {
            label: "Low".into(),
            value: "low".into(),
        },
        domain::ControlOption {
            label: "High".into(),
            value: "high".into(),
        },
    ];
    select.initial = Some("high".into());
    let mut date = control(
        "Due date",
        domain::ControlKind::DatePicker,
        domain::ControlStyle::Default,
        "due",
    );
    date.initial = Some("2026-05-03".into());
    let mut m = from(
        "C1",
        &at(T0, 1),
        "u2",
        "Deploy request: api v2.4 to production",
    );
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![domain::Inline::Text {
                text: "Deploy request: api v2.4 to production".into(),
                style: Default::default(),
            }]),
            Block::Actions(vec![
                control(
                    "Approve",
                    domain::ControlKind::Button,
                    domain::ControlStyle::Primary,
                    "approve",
                ),
                control(
                    "Reject",
                    domain::ControlKind::Button,
                    domain::ControlStyle::Danger,
                    "reject",
                ),
                control(
                    "Details",
                    domain::ControlKind::Button,
                    domain::ControlStyle::Default,
                    "details",
                ),
                select,
                date,
                domain::Control {
                    action: action("more"),
                    ..domain::Control::inert("Later", domain::ControlKind::Overflow)
                },
            ]),
        ]),
    }));
    p.add_messages(&cid("C1"), vec![m]);
    let mut s = scenario("app_controls", p);
    s.open = Some(cid("C1"));
    s
}

/// An older app message: the buttons and menus sit under its attachment card.
fn app_controls_attachment() -> Scenario {
    let caps = domain::Capabilities {
        interactive_controls: true,
        ..domain::ChatProvider::capabilities(&base()).clone()
    };
    let p = base().with_capabilities(caps);
    p.add_conversation(conv("C1", "general"));
    let control = |label: &str, kind: domain::ControlKind, id: &str| domain::Control {
        action: Some(Arc::new(domain::ControlRef {
            action_id: id.into(),
            block_id: "a1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        ..domain::Control::inert(label, kind)
    };
    let approve = domain::Control {
        style: domain::ControlStyle::Primary,
        ..control("Approve", domain::ControlKind::Button, "approve")
    };
    let reject = domain::Control {
        style: domain::ControlStyle::Danger,
        ..control("Reject", domain::ControlKind::Button, "reject")
    };
    let mut assign = control("Move to", domain::ControlKind::Select, "move");
    assign.options = vec![domain::ControlOption {
        label: "Next week".into(),
        value: "next".into(),
    }];
    assign.headings = vec![(0, "Later".into())];
    let link = domain::Control {
        url: Some("https://example.invalid/requests/1".into()),
        ..domain::Control::inert("View request", domain::ControlKind::Button)
    };
    // Its choices are loaded by the app, so it cannot be pressed here.
    let search = domain::Control::inert("Find a room", domain::ControlKind::Select);
    let mut m = from("C1", &at(T0, 1), "u2", "A new request");
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Card(domain::Card {
                color: Some(0x002e_7d32),
                author: None,
                title: Some(domain::Inline::Text {
                    text: "Room booking".into(),
                    style: Default::default(),
                }),
                body: vec![Block::Paragraph(vec![domain::Inline::Text {
                    text: "Friday, 10:00 to 11:00".into(),
                    style: Default::default(),
                }])],
                fields: Vec::new(),
                image: None,
                thumb: None,
                footer: None,
            }),
            Block::Actions(vec![approve, reject, assign, link, search]),
        ]),
    }));
    p.add_messages(&cid("C1"), vec![m]);
    let mut s = scenario("app_controls_attachment", p);
    s.open = Some(cid("C1"));
    s
}

/// An app message whose button and select name a standard and a custom emoji.
fn app_controls_emoji() -> Scenario {
    let caps = domain::Capabilities {
        interactive_controls: true,
        ..domain::ChatProvider::capabilities(&base()).clone()
    };
    let p = base().with_capabilities(caps);
    p.add_conversation(conv("C1", "general"));
    let control = |label: &str, kind: domain::ControlKind, id: &str| domain::Control {
        action: Some(Arc::new(domain::ControlRef {
            action_id: id.into(),
            block_id: "b1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        custom_emoji: vec!["bento".into()],
        ..domain::Control::inert(label, kind)
    };
    let order = domain::Control {
        style: domain::ControlStyle::Primary,
        ..control(
            "\u{1f60b} Order :bento:",
            domain::ControlKind::Button,
            "order",
        )
    };
    let mut drink = control("Drink", domain::ControlKind::Select, "drink");
    drink.options = vec![domain::ControlOption {
        label: "\u{1f600} Tea :bento:".into(),
        value: "tea".into(),
    }];
    drink.initial = Some("tea".into());
    let mut m = from("C1", &at(T0, 1), "u2", "Lunch order for Friday");
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![domain::Inline::Text {
                text: "Lunch order for Friday".into(),
                style: Default::default(),
            }]),
            Block::Actions(vec![order, drink]),
        ]),
    }));
    p.add_messages(&cid("C1"), vec![m]);
    let mut s = scenario("app_controls_emoji", p);
    s.open = Some(cid("C1"));
    s.custom_emoji_capability = true;
    s.provider.add_custom_emoji(CustomEmoji {
        shortcode: "bento".into(),
        image: ImageRef::Web("https://example.invalid/emoji/bento.png".into()),
    });
    s
}

/// An app message with buttons in the cells of a table.
fn app_table_buttons() -> Scenario {
    let caps = domain::Capabilities {
        interactive_controls: true,
        ..domain::ChatProvider::capabilities(&base()).clone()
    };
    let p = base().with_capabilities(caps);
    p.add_conversation(conv("C1", "general"));
    let button = |label: &str, style: domain::ControlStyle, id: &str| domain::Control {
        style,
        action: Some(Arc::new(domain::ControlRef {
            action_id: id.into(),
            block_id: "t1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        ..domain::Control::inert(label, domain::ControlKind::Button)
    };
    let text = |t: &str| {
        vec![domain::Inline::Text {
            text: t.into(),
            style: Default::default(),
        }]
    };
    let water = button("Water :bento:", domain::ControlStyle::Primary, "water");
    let water = domain::Control {
        custom_emoji: vec!["bento".into()],
        ..water
    };
    let remove = button("Remove", domain::ControlStyle::Danger, "remove");
    let guide = domain::Control {
        url: Some("https://example.invalid/plants/1".into()),
        ..button("Care guide", domain::ControlStyle::Default, "guide")
    };
    // No action: it cannot be pressed here.
    let order = domain::Control::inert("Order soil", domain::ControlKind::Button);
    let cell = |row: usize, cell: usize, control: &domain::Control| domain::CellControl {
        row,
        cell,
        control: control.clone(),
    };
    let mut m = from("C1", &at(T0, 1), "u2", "Plants to look after");
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(text("Plants to look after")),
            Block::Table {
                header: true,
                rows: vec![
                    vec![text("Plant"), text("Task"), text("More")],
                    vec![text("Fern"), text("Water :bento:"), text("Care guide")],
                    vec![text("Cactus"), text("Remove"), text("Order soil")],
                ],
                controls: vec![
                    cell(1, 1, &water),
                    cell(1, 2, &guide),
                    cell(2, 1, &remove),
                    cell(2, 2, &order),
                ],
            },
        ]),
    }));
    p.add_messages(&cid("C1"), vec![m]);
    let mut s = scenario("app_table_buttons", p);
    s.open = Some(cid("C1"));
    s.custom_emoji_capability = true;
    s.provider.add_custom_emoji(CustomEmoji {
        shortcode: "bento".into(),
        image: ImageRef::Web("https://example.invalid/emoji/bento.png".into()),
    });
    s
}

/// An app's form dialog over the window, one field with an error.
fn app_form() -> Scenario {
    let mut s = general(
        "app_form",
        vec![from("C1", &at(T0, 1), "u2", "Use /ticket to file one.")],
    );
    let field =
        |block: &str, label: &str, optional: bool, kind: domain::FormFieldKind| domain::FormField {
            block_id: block.into(),
            action_id: format!("{block}-a").into(),
            label: label.into(),
            optional,
            hint: None,
            kind,
        };
    s.custom_emoji_capability = true;
    s.provider.add_custom_emoji(CustomEmoji {
        shortcode: "bento".into(),
        image: ImageRef::Web("https://example.invalid/emoji/bento.png".into()),
    });
    let text = |t: &str, bold: bool| domain::Inline::Text {
        text: t.into(),
        style: domain::Style {
            bold,
            ..domain::Style::default()
        },
    };
    let emoji = |name: &str, unicode: Option<&str>| {
        domain::Inline::Emoji(domain::EmojiRef {
            shortcode: name.into(),
            unicode: unicode.map(Into::into),
            skin_tone: None,
        })
    };
    let about = domain::FormFieldKind::Info(vec![
        Block::Heading(vec![text("Team lunch order", false)]),
        Block::Paragraph(vec![
            text("Orders close at ", false),
            text("noon", true),
            text(". ", false),
            domain::Inline::Link {
                url: "https://example.test/menu".into(),
                label: Some("See this week's menu".into()),
                style: domain::Style::default(),
            },
            text(" ", false),
            emoji("yum", Some("\u{1f60b}")),
            text(" ", false),
            emoji("bento", None),
        ]),
    ]);
    let form = domain::Form {
        id: domain::FormId("f1".into()),
        title: "Lunch order".into(),
        submit: None,
        close: None,
        app_name: Some("Canteen".into()),
        custom_emoji: vec!["bento".into()],
        literal_texts: vec![],
        fields: vec![
            field("about", "", true, about),
            field(
                "title",
                "Dish :bento:",
                false,
                domain::FormFieldKind::Text {
                    multiline: false,
                    format: Default::default(),
                    placeholder: Some("What would you like?".into()),
                    initial: None,
                },
            ),
            field(
                "prio",
                "Drink",
                true,
                domain::FormFieldKind::Select {
                    options: vec![domain::ControlOption {
                        label: "Tea :bento:".into(),
                        value: "tea".into(),
                    }],
                    headings: vec![],
                    placeholder: None,
                    initial: Some("tea".into()),
                },
            ),
            field(
                "due",
                "Delivery day",
                true,
                domain::FormFieldKind::Date {
                    initial: Some("2026-05-03".into()),
                },
            ),
        ],
    };
    s.app_form = Some((form, vec![("title".into(), "Enter a dish.".into())]));
    s
}

/// A lunch order dialog with `fields`, to show one kind of control each.
fn lunch_dialog(name: &'static str, fields: Vec<(&str, bool, domain::FormFieldKind)>) -> Scenario {
    let mut s = general(
        name,
        vec![from("C1", &at(T0, 1), "u2", "Use /lunch to order.")],
    );
    let form = domain::Form {
        id: domain::FormId(name.into()),
        title: "Lunch order".into(),
        submit: None,
        close: None,
        app_name: Some("Canteen".into()),
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: fields
            .into_iter()
            .map(|(label, optional, kind)| domain::FormField {
                block_id: label.into(),
                action_id: label.into(),
                label: label.into(),
                optional,
                hint: None,
                kind,
            })
            .collect(),
    };
    s.app_form = Some((form, Vec::new()));
    s
}

fn lunch_options(names: &[&str]) -> Vec<domain::ControlOption> {
    names
        .iter()
        .map(|&n| domain::ControlOption {
            label: n.into(),
            value: n.into(),
        })
        .collect()
}

/// Radio buttons, chosen items that can be removed and a link field.
fn app_form_choices() -> Scenario {
    use domain::FormFieldKind as K;
    lunch_dialog(
        "app_form_choices",
        vec![
            (
                "Portion",
                false,
                K::Radio {
                    options: lunch_options(&["Small", "Large"]),
                    initial: Some("Small".into()),
                },
            ),
            (
                "Sides",
                false,
                K::MultiSelect {
                    options: lunch_options(&["Bread", "Fruit", "Salad"]),
                    headings: vec![],
                    placeholder: Some("Pick some sides".into()),
                    initial: vec!["Bread".into(), "Fruit".into()],
                },
            ),
            (
                "Recipe link",
                true,
                K::Text {
                    multiline: false,
                    format: domain::TextFormat::Link,
                    placeholder: None,
                    initial: None,
                },
            ),
        ],
    )
}

/// A drop-down with more options than fit, for its open list.
fn app_form_long_list() -> Scenario {
    use domain::FormFieldKind as K;
    let dishes: Vec<String> = (1..=30).map(|i| format!("Daily dish {i}")).collect();
    let dishes: Vec<&str> = dishes.iter().map(String::as_str).collect();
    lunch_dialog(
        "app_form_long_list",
        vec![
            (
                "Main dish",
                false,
                K::Select {
                    options: lunch_options(&dishes),
                    headings: vec![],
                    placeholder: None,
                    initial: None,
                },
            ),
            (
                "Extras",
                true,
                K::Checkboxes {
                    options: lunch_options(&["Napkins", "Cutlery"]),
                    initial: vec![],
                },
            ),
            ("Pickup time", true, K::Time { initial: None }),
            (
                "Recipe link",
                true,
                K::Text {
                    multiline: false,
                    format: domain::TextFormat::Link,
                    placeholder: None,
                    initial: None,
                },
            ),
        ],
    )
}

/// Check boxes, a time, a person picker and a required field that cannot be
/// shown, so Submit is off.
fn app_form_blocked() -> Scenario {
    use domain::FormFieldKind as K;
    lunch_dialog(
        "app_form_blocked",
        vec![
            (
                "Extras",
                true,
                K::Checkboxes {
                    options: lunch_options(&["Napkins", "Cutlery"]),
                    initial: vec!["Napkins".into()],
                },
            ),
            (
                "Pickup time",
                true,
                K::Time {
                    initial: Some("12:30".into()),
                },
            ),
            (
                "Deliver to",
                true,
                K::Pick {
                    what: domain::PickKind::Person,
                    multiple: false,
                    placeholder: None,
                    initial: vec![],
                    current: false,
                },
            ),
            ("Receipt", false, K::Unsupported),
        ],
    )
}

/// A live call `mins` minutes before the scripted now.
fn live_call(c: &str, who: &[&str], mins: u64) -> domain::LiveCall {
    domain::LiveCall {
        id: domain::LiveCallId(Arc::from(format!("H-{c}"))),
        conversation: cid(c),
        participants: who.iter().map(|u| uid(u)).collect::<Vec<_>>().into(),
        started: (NOW_SECS - mins * 60) as i64,
        created_by: who.first().map(|u| uid(u)),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Vec::new().into(),
        declined: Vec::new().into(),
    }
}

/// A message whose body is one call card.
fn call_message(t: &str, author: &str, plain: &str, card: domain::CallCard) -> Message {
    let mut m = from("C1", t, author, plain);
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![Block::Call(card)]),
    }));
    m
}

/// The live_call bar, the sidebar mark and the three kinds of call card.
fn live_call_awareness(name: &'static str, self_in: bool) -> Scenario {
    let who: &[&str] = if self_in {
        &["u1", "u2", "u3"]
    } else {
        &["u2", "u3", "u4", "u5", "u6", "u7"]
    };
    let started = (NOW_SECS - 12 * 60) as i64;
    let people = |ids: &[&str]| -> Arc<[domain::UserId]> {
        ids.iter().map(|u| uid(u)).collect::<Vec<_>>().into()
    };
    let msgs = vec![
        call_message(
            &at(T0 + 60, 1),
            "u2",
            "Call",
            domain::CallCard {
                kind: domain::CallKind::Live,
                title: None,
                join_url: None,
                started: Some(T0 as i64 + 60),
                ended: Some(T0 as i64 + 60 + 15 * 60),
                participants: people(&["u2", "u3"]),
                created_by: Some(uid("u2")),
            },
        ),
        call_message(
            &at(T0 + 120, 1),
            "u4",
            "Call: Meetly",
            domain::CallCard {
                kind: domain::CallKind::External {
                    provider: Arc::from("Meetly"),
                },
                title: Some(Arc::from("Design review")),
                join_url: Some(Arc::from("https://meet.example.com/design-review")),
                started: None,
                ended: None,
                participants: people(&[]),
                created_by: None,
            },
        ),
        call_message(
            &at(T0 + 180, 1),
            "u2",
            "Call",
            domain::CallCard {
                kind: domain::CallKind::Live,
                title: None,
                join_url: None,
                started: Some(started),
                ended: None,
                participants: people(who),
                created_by: Some(uid("u3")),
            },
        ),
    ];
    let mut s = general(name, msgs);
    for (id, n) in [("u5", "Dee Park"), ("u6", "Eli Ford"), ("u7", "Fay Gray")] {
        s.provider.add_member(member(id, n));
    }
    s.provider.add_conversation(conv("C2", "random"));
    s.live_calls = vec![live_call("C1", who, 12), live_call("C2", &["u3", "u4"], 3)];
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// What a `call_pill` scenario shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PillShot {
    /// The pill alone: nothing else of the call is over the conversation.
    Closed,
    /// The panel under the pill: the people and the controls.
    Open,
    /// The panel while the call connects slowly (no mute control yet).
    Connecting,
    /// The panel with the device picker, a refused share and a share Parla
    /// cannot show (Open in browser).
    Devices,
    /// The panel after the microphone was denied and the speaker went away.
    Lost,
}

/// What a `live_call_web` scenario shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WebCallShot {
    /// A meeting: a microphone and a camera button.
    Meeting,
    /// In a webinar's audience: neither button, and the line that says so.
    Audience,
    /// Just moved to the stage: both buttons, off, and a line to close.
    OnStage,
}

/// A call in the browser app: its bar is under the conversation's header.
fn live_call_web(name: &'static str, shot: WebCallShot) -> Scenario {
    use components::{CallRoleNote, MediaState, VideoControl, VideoControls};
    let mut s = call_pill(name, PillShot::Closed);
    let audience = shot == WebCallShot::Audience;
    if let Some(c) = &mut s.call {
        (c.mic, c.camera) = match shot {
            WebCallShot::Meeting => (MediaState::Active, MediaState::Inactive),
            WebCallShot::Audience => (MediaState::Unavailable, MediaState::Unavailable),
            WebCallShot::OnStage => (MediaState::Muted, MediaState::Inactive),
        };
        c.show_window = false;
        c.people = Vec::new();
        c.devices = None;
        c.video = Some(VideoControls {
            camera: if audience {
                VideoControl::Unavailable
            } else {
                VideoControl::Off
            },
            screen: VideoControl::Unavailable,
            latest: None,
        });
    }
    s.call_me = None;
    s.call_in_conversation = true;
    // The browser app's `webinar-in-audience` and `webinar-on-stage`.
    s.call_role = match shot {
        WebCallShot::Meeting => None,
        WebCallShot::Audience => Some(CallRoleNote {
            text: "You are in the audience. Nobody sees or hears you.".into(),
            close: None,
        }),
        WebCallShot::OnStage => Some(CallRoleNote {
            text: "You are on stage. Your microphone and camera are off.".into(),
            close: Some("Close".into()),
        }),
    };
    s.call_webinar = match shot {
        WebCallShot::Meeting => Default::default(),
        WebCallShot::Audience => components::CallBarWebinar {
            hand: Some(("Raise hand".into(), false)),
            ..Default::default()
        },
        WebCallShot::OnStage => components::CallBarWebinar {
            attendees: Some(("Attendees".into(), false)),
            leave_stage: Some("Leave the stage".into()),
            ..Default::default()
        },
    };
    s
}

/// What a `webinar_web` scenario shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WebinarShot {
    /// An attendee with their hand up.
    HandUp,
    /// The host's list, nobody in the audience yet.
    Empty,
    /// The host's list with raised hands.
    Hands,
}

/// A webinar in the browser app: an attendee's bar, or the host's with the
/// attendee list beside the conversation.
fn webinar_web(name: &'static str, shot: WebinarShot) -> Scenario {
    use components::{AttendeeLoad, AttendeePanelModel, CallBarWebinar, WebinarPerson};
    let base = if shot == WebinarShot::HandUp {
        WebCallShot::Audience
    } else {
        WebCallShot::Meeting
    };
    let mut s = live_call_web(name, base);
    if shot == WebinarShot::HandUp {
        s.call_webinar.hand = Some(("Hand raised".into(), true));
        return s;
    }
    let person = |user: &str, name: &str, hand: bool| WebinarPerson {
        user: user.to_string().into(),
        name: name.to_string().into(),
        hand,
        ..Default::default()
    };
    let attendees = if shot == WebinarShot::Hands {
        vec![
            WebinarPerson {
                guest: true,
                ..person("guest:1", "Sam Ortiz", true)
            },
            person("u3", "Marco Rossi", true),
            person("u4", "Lena Fischer", false),
        ]
    } else {
        Vec::new()
    };
    s.call_webinar = CallBarWebinar {
        attendees: Some((
            if attendees.is_empty() {
                "Attendees".into()
            } else {
                "Attendees · 2 hands".into()
            },
            true,
        )),
        ..Default::default()
    };
    s.attendees = Some(AttendeePanelModel {
        load: AttendeeLoad::Ready,
        audience: attendees.len() as u32,
        attendees,
        stage: vec![
            WebinarPerson {
                on_stage: true,
                host: true,
                me: true,
                ..person("u1", "Ana Reyes", false)
            },
            WebinarPerson {
                on_stage: true,
                ..person("u2", "Priya Shah", false)
            },
        ],
        moderate: true,
        refused: false,
        copy_link: Some("Copy link".into()),
    });
    s
}

/// The live call's card while you are in that call: "In call" and Open.
fn live_call_card_in_call() -> Scenario {
    let mut s = live_call_awareness("live_call_card_in_call", true);
    // The pill counts the same three people as the card.
    s.call = call_pill("live_call_card_in_call", PillShot::Closed)
        .call
        .map(|mut c| {
            c.participants = 3;
            c.people.truncate(2);
            c
        });
    s
}

/// The main window during a video call: the pill in the window's top row and
/// the conversation, its own call card included, at full height.
fn call_pill(name: &'static str, shot: PillShot) -> Scenario {
    call_pill_in(name, conv("C1", "general"), shot)
}

/// [`call_pill`] in the channel as given.
fn call_pill_in(name: &'static str, channel: domain::Conversation, shot: PillShot) -> Scenario {
    use components::{
        CallBarModel, CallBarPhase, CallPerson, DeviceMenu, MediaState, VideoControl, VideoControls,
    };
    let who = ["u1", "u2", "u3", "u4"];
    let msgs = vec![
        from(
            "C1",
            &at(T0 + 60, 1),
            "u2",
            "Can we look at the agenda now?",
        ),
        call_message(
            &at(T0 + 120, 1),
            "u2",
            "Call",
            domain::CallCard {
                kind: domain::CallKind::Live,
                title: None,
                join_url: None,
                started: Some(NOW_SECS as i64 - 372),
                ended: None,
                participants: who.iter().map(|u| uid(u)).collect::<Vec<_>>().into(),
                created_by: Some(uid("u2")),
            },
        ),
        from(
            "C1",
            &at(T0 + 180, 1),
            "u3",
            "I added the design doc to the list.",
        ),
    ];
    let mut s = general_as(name, channel, msgs);
    for (id, n) in [
        ("u2", "Bob Reyes"),
        ("u3", "Cleo Diaz"),
        ("u4", "Dev Patel"),
    ] {
        s.provider.add_member(member(id, n));
    }
    s.live_calls = vec![live_call("C1", &who, 6)];
    let connecting = shot == PillShot::Connecting;
    let devices = shot == PillShot::Devices;
    // As on the board: this user is muted, so Mute is red.
    let muted = matches!(shot, PillShot::Closed | PillShot::Open);
    let person = |name: &str, speaking: bool, muted: bool| CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted,
    };
    s.call = Some(CallBarModel {
        // Started 6 min 12 s before the fixed clock: "06:12".
        started: Some(NOW_SECS as i64 - 372),
        channel: true,
        in_window: false,
        mic_lost: (shot == PillShot::Lost).then(|| {
            "The microphone is blocked; you can listen but not speak. Allow it in System \
             Settings, Privacy & Security, Microphone, then rejoin."
                .into()
        }),
        speaker_lost: (shot == PillShot::Lost)
            .then(|| "The speaker is unavailable; check your audio output".into()),
        title: "general".into(),
        phase: if connecting {
            CallBarPhase::Loading
        } else {
            CallBarPhase::Live
        },
        mic: if connecting {
            MediaState::Unsupported
        } else if muted {
            MediaState::Muted
        } else {
            MediaState::Active
        },
        camera: MediaState::Unsupported,
        participants: if connecting { 0 } else { 4 },
        load_slow: connecting,
        screen_share_unavailable: devices,
        show_window: true,
        people: if connecting {
            Vec::new()
        } else {
            vec![
                person("Bob Reyes", true, false),
                person("Cleo Diaz", false, false),
                person("Dev Patel", false, true),
            ]
        },
        devices: (!connecting).then(|| DeviceMenu {
            open: devices.then_some(components::DevicePanel::Audio),
            cameras: vec!["FaceTime HD Camera".into(), "Logi 4K Stream Edition".into()],
            camera: Some("Logi 4K Stream Edition".into()),
            inputs: vec!["Built-in Microphone".into(), "USB Mic".into()],
            outputs: vec!["Built-in Speakers".into(), "Headphones".into()],
            input: Some("USB Mic".into()),
            output: None,
        }),
        video: (!connecting).then(|| VideoControls {
            camera: VideoControl::On,
            screen: if devices {
                VideoControl::Refused("The call has as many screen shares as it takes".into())
            } else {
                VideoControl::Off
            },
            latest: devices.then_some(components::VideoSide::Screen),
        }),
    });
    s.call_me = (!connecting).then(|| person("Ana Ruiz", false, muted));
    s.call_open = shot != PillShot::Closed;
    s.call_wide = matches!(shot, PillShot::Closed | PillShot::Open);
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// The title bar alone (with `StageOptions::title_bars`): the search field in
/// the middle of the window with and without the pill.
fn titlebar_call(name: &'static str) -> Scenario {
    call_pill(name, PillShot::Closed)
}

/// The pill in a window `width` wide and at its minimum height, in the header
/// of a channel with people, pins and every button.
fn call_pill_short(name: &'static str, width: gpui::Pixels, shot: PillShot) -> Scenario {
    let mut channel = conv("C1", "general");
    channel.member_count = Some(128);
    let mut s = call_pill_in(name, channel, shot);
    s.call_wide = false;
    s.call_short = Some(width);
    if let Some(devices) = s.call.as_mut().and_then(|c| c.devices.as_mut()) {
        devices.inputs.push("Headset Microphone".into());
        devices.outputs.push("Studio Display Speakers".into());
        devices.cameras.push("Studio Display Camera".into());
    }
    s
}

/// The call window with Keep on top on, at its minimum size.
fn call_window_on_top() -> Scenario {
    let mut s = call_window_screen();
    s.name = "call_window_on_top";
    s
}

/// The call window with its chat panel open: the call's thread (a root and
/// two replies) at the right of the stage, Chat pressed.
fn call_window_chat() -> Scenario {
    let mut s = call_window_screen();
    s.name = "call_window_chat";
    let root_ts = at(T0, 1);
    let mut root = from(
        "C1",
        &root_ts,
        "u2",
        "Notes for the call: agenda and links.",
    );
    root.reply_count = 2;
    root.latest_reply = Some(ts(&at(T0 + 120, 1)));
    root.reply_users = Arc::from([uid("u3"), uid("u4")]);
    let mut r1 = from(
        "C1",
        &at(T0 + 60, 1),
        "u3",
        "Added the design doc to the list.",
    );
    r1.thread_root = Some(ts(&root_ts));
    let mut r2 = from(
        "C1",
        &at(T0 + 120, 1),
        "u4",
        "Thanks, I will read it first.",
    );
    r2.thread_root = Some(ts(&root_ts));
    s.provider.add_messages(&cid("C1"), vec![root, r1, r2]);
    s.thread = Some(ts(&root_ts));
    for c in &mut s.live_calls {
        c.thread = Some(ts(&root_ts));
    }
    s
}

/// The mini call window: Bob Reyes speaking (no camera, so his initials),
/// the call's title, Mute, the camera and Leave.
fn call_mini_window() -> Scenario {
    let mut s = call_window_screen();
    s.name = "call_mini_window";
    s.video = None;
    s
}

/// The share picker over the call window: the Entire screen tab with two
/// displays (the main one chosen), the options, Cancel and Share.
fn call_share_picker() -> Scenario {
    use components::{ShareDisplay, SharePickerModel, ShareWindow};
    let mut s = call_window_screen();
    s.name = "call_share_picker";
    let mut picker = SharePickerModel::loading();
    picker.set_sources(
        vec![
            ShareDisplay {
                id: 1,
                width: 3024,
                height: 1964,
                main: true,
            },
            ShareDisplay {
                id: 2,
                width: 2560,
                height: 1440,
                main: false,
            },
        ],
        vec![ShareWindow {
            id: 7,
            app: "Editor".into(),
            title: "theme.rs".into(),
        }],
    );
    share_stills(&mut picker);
    s.share = Some(ShareStage {
        picker: Some(picker),
        sharing: None,
        viewer: false,
        region: false,
    });
    s
}

/// The share picker on the Window tab with a long window title chosen: Share
/// truncates its name and the permission note stays readable (PAR-050).
fn call_share_picker_window() -> Scenario {
    use components::{ShareDisplay, SharePickerEvent, SharePickerModel, ShareTab, ShareWindow};
    let mut s = call_window_screen();
    s.name = "call_share_picker_window";
    let mut picker = SharePickerModel::loading();
    picker.set_sources(
        vec![ShareDisplay {
            id: 1,
            width: 3024,
            height: 1964,
            main: true,
        }],
        vec![
            ShareWindow {
                id: 7,
                app: "Editor".into(),
                title: "release-notes-draft.md: the long window title of a busy editor".into(),
            },
            ShareWindow {
                id: 8,
                app: "Terminal".into(),
                title: "".into(),
            },
        ],
    );
    picker.apply(SharePickerEvent::Tab(ShareTab::Window));
    share_stills(&mut picker);
    s.share = Some(ShareStage {
        picker: Some(picker),
        sharing: None,
        viewer: false,
        region: false,
    });
    s
}

/// PAR-051: the share picker's Window tab in the call window at its minimum
/// size: the window cards keep a visible row above the options and footer.
fn call_share_picker_window_short() -> Scenario {
    use components::{SharePickerEvent, ShareTab, ShareWindow};
    let mut s = call_share_picker();
    s.name = "call_share_picker_window_short";
    if let Some(p) = s.share.as_mut().and_then(|st| st.picker.as_mut()) {
        let displays = p.displays.clone();
        p.set_sources(
            displays,
            [
                (7, "Editor", "theme.rs"),
                (8, "Browser", "Docs"),
                (9, "Notes", ""),
            ]
            .into_iter()
            .map(|(id, app, title)| ShareWindow {
                id,
                app: app.into(),
                title: title.into(),
            })
            .collect(),
        );
        p.apply(SharePickerEvent::Tab(ShareTab::Window));
        // A short name on Share: a long one squeezing the footer is PAR-050's.
        p.apply(SharePickerEvent::Select(components::ShareSource::Window(9)));
    }
    s
}

/// PAR-053: the share picker on the Region tab: the displays to select a
/// region on, and Select region.
fn call_share_picker_region() -> Scenario {
    use components::{SharePickerEvent, ShareTab};
    let mut s = call_share_picker();
    s.name = "call_share_picker_region";
    if let Some(p) = s.share.as_mut().and_then(|st| st.picker.as_mut()) {
        p.apply(SharePickerEvent::Tab(ShareTab::Region));
    }
    s
}

/// PAR-053: the region overlay over a display with a 400 x 220 point region
/// selected: the dim around it, the frame and handles, its size and the
/// Cancel / Share toolbar.
fn region_overlay_selection() -> Scenario {
    let mut s = call_window_screen();
    s.name = "region_overlay_selection";
    s.region = Some(components::ShareRect {
        x: 120,
        y: 70,
        width: 400,
        height: 220,
    });
    s
}

/// PAR-053: the region overlay before anything is selected: the dim and the
/// hint.
fn region_overlay_hint() -> Scenario {
    let mut s = call_window_screen();
    s.name = "region_overlay_hint";
    s.region = None;
    s
}

/// The call window at its minimum size while you share Display 1 (the pill
/// with Stop) and Cleo shares hers (the viewer's Fit / Actual size and Full
/// screen over it).
fn call_share_presenting() -> Scenario {
    let mut s = call_window_screen();
    s.name = "call_share_presenting";
    if let Some(c) = s.call.as_mut()
        && let Some(v) = c.video.as_mut()
    {
        v.screen = components::VideoControl::On;
    }
    // What you share, as your own stage shows it.
    if let Some(screen) = s.video.as_mut().and_then(|v| v.screen.as_mut()) {
        screen.id = "own-screen".into();
        screen.name = "Display 1".into();
        screen.own = true;
    }
    s.share = Some(ShareStage {
        picker: None,
        sharing: Some("Display 1"),
        viewer: true,
        region: false,
    });
    s
}

/// PAR-053: [`call_share_presenting`] while you share a region of Display 1:
/// the pill offers Change region before Stop.
fn call_share_presenting_region() -> Scenario {
    let mut s = call_share_presenting();
    s.name = "call_share_presenting_region";
    if let Some(sh) = s.share.as_mut() {
        sh.sharing = Some("Region of Display 1");
        sh.region = true;
    }
    s
}

/// [`call_share_presenting`] sharing a display that holds the call window:
/// the preview is paused.
fn call_share_presenting_paused() -> Scenario {
    let mut s = call_share_presenting();
    s.name = "call_share_presenting_paused";
    if let Some(screen) = s.video.as_mut().and_then(|v| v.screen.as_mut()) {
        screen.camera = false;
    }
    s
}

/// Synthetic stills for the share picker's cards: a title bar over two
/// panes, tinted per source.
fn share_stills(picker: &mut components::SharePickerModel) {
    let (w, h) = (96u32, 60u32);
    let stills = picker
        .tab_sources()
        .into_iter()
        .enumerate()
        .filter_map(|(i, source)| {
            let tint = 60 + 50 * (i as u8 % 3);
            let bgra = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .flat_map(|(x, y)| {
                    let v = if y < h / 8 {
                        tint
                    } else if x < w / 3 {
                        tint + 40
                    } else {
                        220
                    };
                    [v, v, tint, 255]
                })
                .collect();
            components::frame_image(w, h, bgra).map(|image| (source, image))
        })
        .collect();
    picker.set_thumbnails(stills);
}

/// The call window: a shared screen with no frame yet (its name in the large
/// view) and the cameras as a strip above the call's controls.
fn call_window_screen() -> Scenario {
    use components::{
        CallBarModel, CallBarPhase, CallPerson, MediaState, VideoControl, VideoControls,
        VideoStageModel, VideoTileModel,
    };
    let mut s = general("call_window_screen", Vec::new());
    for (id, n) in [
        ("u2", "Bob Reyes"),
        ("u3", "Cleo Diaz"),
        ("u4", "Dev Patel"),
    ] {
        s.provider.add_member(member(id, n));
    }
    s.live_calls = vec![live_call("C1", &["u1", "u2", "u3", "u4"], 4)];
    let person = |name: &str, speaking: bool| CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted: false,
    };
    s.call = Some(CallBarModel {
        // Started 6 min 12 s before the fixed clock: "06:12".
        started: Some(NOW_SECS as i64 - 372),
        channel: true,
        in_window: true,
        mic_lost: None,
        speaker_lost: None,
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: 4,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: vec![
            person("Bob Reyes", true),
            person("Cleo Diaz", false),
            person("Dev Patel", false),
        ],
        devices: None,
        video: Some(VideoControls {
            camera: VideoControl::Off,
            screen: VideoControl::Off,
            latest: None,
        }),
    });
    let tile = |id: &str, name: &str, speaking: bool, own: bool| VideoTileModel {
        id: id.to_string().into(),
        name: name.to_string().into(),
        speaking,
        own,
        muted: false,
        camera: true,
        avatar: None,
        face_name: own.then(|| "Ana Ruiz".into()),
    };
    s.video = Some(VideoStageModel {
        cameras: vec![
            tile("pending:u2", "Bob Reyes", true, false),
            tile("pending:u3", "Cleo Diaz", false, false),
            tile("pending:u4", "Dev Patel", false, false),
        ],
        screen: Some(tile("pending:screen:u3", "Cleo Diaz", false, false)),
        fill: false,
        focus: None,
        mode: components::StageLayout::Grid,
    });
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// The call window as board LiveCall draws it, with what the call reports:
/// four cameras (no frames yet), Cleo and this user muted (the badges), the
/// people count in the header, Chat in the controls and the mute shortcut.
fn call_window_live_call() -> Scenario {
    call_window_live_call_named("call_window_live_call")
}

/// The call window as `call_window_live_call`, after this user added people:
/// Add people in the controls, Eve still ringing and Fay declined, each with
/// the word in the row over the controls.
fn call_window_ringing() -> Scenario {
    let mut s = call_window_live_call_named("call_window_ringing");
    for (id, n) in [("u5", "Eve Park"), ("u6", "Fay Lin")] {
        s.provider.add_member(member(id, n));
    }
    s.call_invite = true;
    s.call_pending = vec![
        components::CallPending {
            name: "Eve Park".into(),
            declined: false,
        },
        components::CallPending {
            name: "Fay Lin".into(),
            declined: true,
        },
    ];
    for c in &mut s.live_calls {
        c.invited = vec![uid("u5"), uid("u6")].into();
        c.declined = vec![uid("u6")].into();
    }
    s
}

fn call_window_live_call_named(name: &'static str) -> Scenario {
    use components::{
        CallBarModel, CallBarPhase, CallPerson, MediaState, VideoControl, VideoControls,
        VideoStageModel, VideoTileModel,
    };
    let mut s = general(name, Vec::new());
    for (id, n) in [
        ("u2", "Bob Reyes"),
        ("u3", "Cleo Diaz"),
        ("u4", "Dev Patel"),
    ] {
        s.provider.add_member(member(id, n));
    }
    s.live_calls = vec![live_call("C1", &["u1", "u2", "u3", "u4"], 4)];
    let person = |name: &str, speaking: bool, muted: bool| CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted,
    };
    s.call = Some(CallBarModel {
        // Started 6 min 12 s before the fixed clock: "06:12".
        started: Some(NOW_SECS as i64 - 372),
        channel: true,
        in_window: true,
        mic_lost: None,
        speaker_lost: None,
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Muted,
        camera: MediaState::Active,
        participants: 4,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: vec![
            person("Bob Reyes", true, false),
            person("Cleo Diaz", false, true),
            person("Dev Patel", false, false),
        ],
        devices: None,
        video: Some(VideoControls {
            camera: VideoControl::On,
            screen: VideoControl::Off,
            latest: None,
        }),
    });
    let tile = |id: &str, name: &str, speaking: bool, own: bool, muted: bool| VideoTileModel {
        id: id.to_string().into(),
        name: name.to_string().into(),
        speaking,
        own,
        muted,
        camera: true,
        avatar: None,
        face_name: own.then(|| "Ana Ruiz".into()),
    };
    s.video = Some(VideoStageModel {
        cameras: vec![
            tile("pending:u2", "Bob Reyes", true, false, false),
            tile("pending:u3", "Cleo Diaz", false, false, true),
            tile("pending:u4", "Dev Patel", false, false, false),
            tile("own", "You", false, true, true),
        ],
        screen: None,
        fill: false,
        focus: None,
        mode: components::StageLayout::Grid,
    });
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// The call window of a call with raised hands and reactions (PAR-092): Cleo
/// and this user have a hand up, Bob's tada is on his tile and the React
/// popover is open over the control row.
fn call_window_gestures() -> Scenario {
    let mut s = call_window_live_call();
    s.name = "call_window_gestures";
    s.gestures = Some(GestureStage {
        hand_up: true,
        hands: vec!["pending:u3", "own"],
        reactions: vec![("pending:u2", "tada")],
        react_open: true,
    });
    s
}

/// The call window with everyone in the call: Bob (camera, no frame yet) and
/// Cleo (muted) and Dev (speaking) as avatar tiles, and this user last, also
/// an avatar (camera off).
fn call_window_avatars() -> Scenario {
    use components::{
        CallBarModel, CallBarPhase, CallPerson, MediaState, VideoControl, VideoControls,
        VideoStageModel, VideoTileModel,
    };
    let mut s = general("call_window_avatars", Vec::new());
    for (id, n) in [
        ("u2", "Bob Reyes"),
        ("u3", "Cleo Diaz"),
        ("u4", "Dev Patel"),
    ] {
        s.provider.add_member(member(id, n));
    }
    s.live_calls = vec![live_call("C1", &["u1", "u2", "u3", "u4"], 4)];
    let person = |name: &str, speaking: bool, muted: bool| CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted,
    };
    s.call = Some(CallBarModel {
        started: Some(NOW_SECS as i64 - 372),
        channel: true,
        in_window: true,
        mic_lost: None,
        speaker_lost: None,
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: 4,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: vec![
            person("Bob Reyes", false, false),
            person("Cleo Diaz", false, true),
            person("Dev Patel", true, false),
        ],
        devices: None,
        video: Some(VideoControls {
            camera: VideoControl::Off,
            screen: VideoControl::Off,
            latest: None,
        }),
    });
    let tile = |id: &str, name: &str, speaking: bool, own: bool, muted: bool, camera: bool| {
        VideoTileModel {
            id: id.to_string().into(),
            name: name.to_string().into(),
            speaking,
            own,
            muted,
            camera,
            avatar: None,
            face_name: own.then(|| "Ana Ruiz".into()),
        }
    };
    s.video = Some(VideoStageModel {
        cameras: vec![
            tile("pending:u2", "Bob Reyes", false, false, false, true),
            tile("avatar:u3", "Cleo Diaz", false, false, true, false),
            tile("avatar:u4", "Dev Patel", true, false, false, false),
            tile("own", "You", false, true, false, false),
        ],
        screen: None,
        fill: false,
        focus: None,
        mode: components::StageLayout::Grid,
    });
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// The call window's grid with `count` cameras, this user's last, for a tall
/// window (the grid sits in the middle of the stage).
fn call_window_tall(name: &'static str, count: usize) -> Scenario {
    let mut s = call_window_avatars();
    s.name = name;
    if let Some(video) = &mut s.video {
        let own = video.cameras.pop();
        video.cameras.truncate(count - 1);
        video.cameras.extend(own);
    }
    s
}

/// The call window in the speaker view: Dev (speaking, no camera) large, and
/// Bob (camera), Cleo (muted, avatar) and this user in the strip below.
fn call_window_speaker() -> Scenario {
    use components::{
        CallBarModel, CallBarPhase, CallPerson, MediaState, VideoControl, VideoControls,
        VideoStageModel, VideoTileModel,
    };
    let mut s = general("call_window_speaker", Vec::new());
    for (id, n) in [
        ("u2", "Bob Reyes"),
        ("u3", "Cleo Diaz"),
        ("u4", "Dev Patel"),
    ] {
        s.provider.add_member(member(id, n));
    }
    s.live_calls = vec![live_call("C1", &["u1", "u2", "u3", "u4"], 4)];
    let person = |name: &str, speaking: bool, muted: bool| CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted,
    };
    s.call = Some(CallBarModel {
        started: Some(NOW_SECS as i64 - 372),
        channel: true,
        in_window: true,
        mic_lost: None,
        speaker_lost: None,
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: 4,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: vec![
            person("Bob Reyes", false, false),
            person("Cleo Diaz", false, true),
            person("Dev Patel", true, false),
        ],
        devices: None,
        video: Some(VideoControls {
            camera: VideoControl::Off,
            screen: VideoControl::Off,
            latest: None,
        }),
    });
    let tile = |id: &str, name: &str, speaking: bool, own: bool, muted: bool, camera: bool| {
        VideoTileModel {
            id: id.to_string().into(),
            name: name.to_string().into(),
            speaking,
            own,
            muted,
            camera,
            avatar: None,
            face_name: own.then(|| "Ana Ruiz".into()),
        }
    };
    s.video = Some(VideoStageModel {
        cameras: vec![
            tile("camera:u2", "Bob Reyes", false, false, false, true),
            tile("avatar:u3", "Cleo Diaz", false, false, true, false),
            tile("avatar:u4", "Dev Patel", true, false, false, false),
            tile("own", "You", false, true, false, false),
        ],
        screen: None,
        fill: false,
        focus: Some("avatar:u4".into()),
        mode: components::StageLayout::Speaker,
    });
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// No live_call runs where one can start: no bar above the timeline, the
/// header's LiveCall button starts one.
fn live_call_start() -> Scenario {
    let mut s = general("live_call_start", Vec::new());
    s.start_live_call = true;
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

fn sign_in_form() -> Scenario {
    let mut s = scenario("sign_in_form", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_form = true;
    s
}

fn sign_in_long() -> Scenario {
    let mut s = scenario("sign_in_long", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_long = true;
    s
}

fn sign_in_form_long() -> Scenario {
    let mut s = scenario("sign_in_form_long", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_form = true;
    s.sign_in_long = true;
    s
}

fn sign_in_error() -> Scenario {
    let mut s = scenario("sign_in_error", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_error = true;
    s
}

fn sign_in_waiting() -> Scenario {
    let mut s = scenario("sign_in_waiting", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_waiting = true;
    s
}

fn sign_in_other_host() -> Scenario {
    let mut s = scenario("sign_in_other_host", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s.sign_in_other_host = true;
    s
}

/// The other host's name is wider than its card: it wraps, whole.
fn sign_in_other_host_long() -> Scenario {
    let mut s = scenario(
        "sign_in_other_host_long",
        FakeProvider::new("w0", uid(SELF)),
    );
    s.sign_in = true;
    s.sign_in_other_host = true;
    s.sign_in_long = true;
    s
}

fn sign_in() -> Scenario {
    let mut s = scenario("sign_in", FakeProvider::new("w0", uid(SELF)));
    s.sign_in = true;
    s
}

/// The native list after a sign-in found three workspaces: one to add, one
/// that needs SSO, and one already in Parla.
fn workspace_picker() -> Scenario {
    use domain::ChatProvider as _;
    let p = FakeProvider::new("w1", uid(SELF));
    p.set_workspace_name("Example Workspace");
    let added = p.workspace().id.0.to_string();
    let mut s = scenario("workspace_picker", p);
    let row = |id: &str, name: &str, domain: &str, sso: bool, added: bool, updating: bool| {
        components::workspace_picker::WorkspaceChoice {
            id: id.into(),
            name: name.into(),
            domain: domain.into(),
            icon: None,
            sso,
            two_factor: false,
            signed_out: false,
            added,
            updated: added && !updating,
            updating,
            update_error: false,
            needs_sign_in: false,
        }
    };
    s.workspace_picker = Some(vec![
        row("T0101", "Acme Corp", "acme.example", false, false, false),
        row("T0102", "Globex Labs", "globex.example", true, false, false),
        row(
            &added,
            "Example Workspace",
            "example.example",
            false,
            true,
            true,
        ),
    ]);
    s
}

/// Presence dots: the sidebar's direct messages, the open direct message's
/// header and the profile panel, one person active and one away.
fn presence_dots() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "presence_dots";
    s.draft = None;
    s.open = Some(cid("D1"));
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s.provider.add_member(member("u2", "Ana Reyes"));
    s.provider.add_member(member("u3", "Ben Okafor"));
    let mut p = profile_of("u2", "Ana Reyes");
    p.title = Some(Arc::from("Staff engineer"));
    p.tz = Some(Arc::from("Asia/Kolkata"));
    s.profile = Some(ProfileStage {
        profile: p,
        dm: true,
        dnd_secs: None,
        live_call: false,
        presence_setting: None,
        dialog: false,
        dialog_custom: false,
        dialog_preset: None,
        failed: false,
        picture_view: None,
        picture_menu: false,
        edit: false,
        editor: false,
    });
    s.presence = vec![(uid("u2"), true), (uid("u3"), false)];
    s
}

/// The sidebar with a Starred section (a channel and a direct message) above
/// Channels and Direct messages; the starred channel is muted.
fn sidebar_starred() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "sidebar_starred";
    s.starred = vec![cid("C4"), cid("D1")];
    s
}

/// The header's title menu of a starred channel (board ChannelMenus).
fn title_menu_channel() -> Scenario {
    let mut s = sidebar_starred();
    s.name = "title_menu_channel";
    s.starred.push(cid("C1"));
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

fn sidebar_busy() -> Scenario {
    let p = base();
    let mut rows = Vec::new();
    for (id, name) in [
        ("C1", "general"),
        ("C2", "design"),
        ("C3", "random"),
        ("C4", "releases"),
    ] {
        rows.push(conv(id, name));
    }
    rows[1].unread = true;
    rows[2].unread = true;
    rows[2].mentions = 3;
    rows[3].is_muted = true;
    let mut private = conv("C5", "leads");
    private.kind = ConversationKind::PrivateChannel;
    rows.push(private);
    for (id, name, peer) in [("D1", "Ana Reyes", "u2"), ("D2", "Ben Okafor", "u3")] {
        let mut d = conv(id, name);
        d.kind = ConversationKind::Direct;
        d.peer = Some(uid(peer));
        rows.push(d);
    }
    rows[5].unread = true;
    rows[5].mentions = 1;
    let mut g = conv("G1", "Ana, Ben, Cy");
    g.kind = ConversationKind::Group;
    rows.push(g);
    for c in rows {
        p.add_conversation(c);
    }
    p.add_message(from("C2", &at(T0, 1), "u2", "Updated mockups are up."));
    p.add_message(from("C3", &at(T0, 2), "u3", "@Me lunch at noon?"));
    let mut s = scenario("sidebar_busy", p);
    s.open = Some(cid("C1"));
    // Drafts are keyed by conversation in the store; the scenario flags C2's.
    s.draft = Some(Draft {
        text: "Half-written reply".into(),
        ..Default::default()
    });
    s
}

/// The busy sidebar with the rail, named for the sidebar-width baselines;
/// the width itself is a stage option (`sidebar_width`, `sidebar_collapsed`).
fn sidebar_width_scenario(name: &'static str) -> Scenario {
    let mut s = sidebar_busy();
    s.name = name;
    s.draft = None;
    s.chrome = Some(Chrome {
        me: true,
        icon: None,
        rail: None,
    });
    s
}

fn sidebar_width_default() -> Scenario {
    sidebar_width_scenario("sidebar_width_default")
}

fn sidebar_width_min() -> Scenario {
    sidebar_width_scenario("sidebar_width_min")
}

fn sidebar_width_max() -> Scenario {
    sidebar_width_scenario("sidebar_width_max")
}

fn sidebar_collapsed() -> Scenario {
    sidebar_width_scenario("sidebar_collapsed")
}

fn timeline_rich() -> Scenario {
    let day1 = T0;
    let day2 = T0 + DAY;
    let mut edited = from(
        "C1",
        &at(day1 + 120, 1),
        "u3",
        "Standup moved to 10:30 (edited)",
    );
    edited.edited = Some(ts(&at(day1 + 180, 1)));
    general(
        "timeline_rich",
        vec![
            from(
                "C1",
                &at(day1, 1),
                "u2",
                "Morning all. Release notes draft is ready.",
            ),
            from(
                "C1",
                &at(day1 + 30, 1),
                "u2",
                "Second message in the same group.",
            ),
            edited,
            from(
                "C1",
                &at(day2, 1),
                "u4",
                "Run `mise run test` before pushing, then see https://example.com/docs/testing for details.",
            ),
            from("C1", &at(day2 + 60, 1), "u2", "@Me can you review this?"),
            from(
                "C1",
                &at(day2 + 90, 1),
                "u3",
                "```\nfn main() {\n    println!(\"hello\");\n}\n```",
            ),
        ],
    )
}

// The plugin scenarios feed `ViewTree`s straight into the renderer. A small
// builder keeps the flat, parent-indexed shape readable in the fixture data.
struct TreeBuilder {
    nodes: Vec<ViewNode>,
}

impl TreeBuilder {
    fn new(root: ViewNodeKind) -> Self {
        Self {
            nodes: vec![ViewNode {
                id: None,
                parent: None,
                kind: root,
            }],
        }
    }

    fn add(&mut self, parent: u32, kind: ViewNodeKind) -> u32 {
        let ix = self.nodes.len() as u32;
        self.nodes.push(ViewNode {
            id: None,
            parent: Some(parent),
            kind,
        });
        ix
    }

    fn id(&mut self, parent: u32, id: &str, kind: ViewNodeKind) -> u32 {
        let ix = self.nodes.len() as u32;
        self.nodes.push(ViewNode {
            id: Some(id.into()),
            parent: Some(parent),
            kind,
        });
        ix
    }

    fn arc(self) -> Arc<ViewTree> {
        Arc::new(ViewTree {
            nodes: self.nodes,
            header: None,
        })
    }

    fn arc_with_header(self, header: HeaderSpec) -> Arc<ViewTree> {
        Arc::new(ViewTree {
            nodes: self.nodes,
            header: Some(header),
        })
    }
}

fn vspan(s: &str) -> ViewSpan {
    ViewSpan {
        text: s.into(),
        bold: false,
        italic: false,
        code: false,
        link: None,
    }
}

fn vcode_span(s: &str) -> ViewSpan {
    ViewSpan {
        code: true,
        ..vspan(s)
    }
}

fn vtext(s: &str) -> ViewNodeKind {
    ViewNodeKind::Text(vec![vspan(s)])
}

fn vheading(s: &str) -> ViewNodeKind {
    ViewNodeKind::Heading(s.into())
}

fn vlabel(s: &str) -> ViewNodeKind {
    ViewNodeKind::Label(s.into())
}

fn vcaption(s: &str) -> ViewNodeKind {
    ViewNodeKind::Caption(s.into())
}

fn vbutton(label: &str, look: ButtonLook) -> ViewNodeKind {
    ViewNodeKind::Button(ButtonBlock {
        label: label.into(),
        look,
        disabled: false,
    })
}

fn vbadge(text: &str, tone: Tone) -> ViewNodeKind {
    ViewNodeKind::Badge(BadgeBlock {
        text: text.into(),
        tone,
    })
}

fn vchip(text: &str) -> ViewNodeKind {
    ViewNodeKind::Chip(text.into())
}

fn vdiff_line(kind: DiffLineKind, text: &str) -> DiffLine {
    DiffLine {
        kind,
        text: text.into(),
    }
}

/// The pull request card as the GitHub plugin's `cards::pull` builds it: the
/// facts as one selectable row (a click opens the panel), then the buttons.
fn preview_pull_request() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    let list = t.id(
        0,
        "open-panel",
        ViewNodeKind::List(client_plugin_view::ListBlock {
            selectable: true,
            load_more: false,
        }),
    );
    let body = t.add(list, ViewNodeKind::Column);
    t.add(body, vcaption("northwind/parla \u{b7} #385"));
    t.add(
        body,
        vheading("feat(themes): Parla Light and Parla Dark brand themes as defaults"),
    );
    let state = t.add(body, ViewNodeKind::Row);
    t.add(state, vbadge("Open", Tone::Success));
    t.add(
        state,
        ViewNodeKind::Avatar(client_plugin_view::AvatarBlock {
            name: "jweber".into(),
            url: None,
        }),
    );
    t.add(
        state,
        ViewNodeKind::Text(vec![
            vspan("jweber wants to merge 1 commit into "),
            vcode_span("main"),
        ]),
    );
    let status = t.add(body, ViewNodeKind::Row);
    t.add(status, vbadge("12 passed", Tone::Success));
    t.add(status, vbadge("1 failed clippy", Tone::Danger));
    t.add(status, vbadge("Review required", Tone::Warning));
    t.add(body, vtext("+142 \u{2212}37 \u{b7} 14 files"));
    let labels = t.add(body, ViewNodeKind::Row);
    t.add(labels, vchip("themes"));
    t.add(labels, vchip("design"));
    t.add(labels, vchip("needs-docs"));
    let actions = t.add(0, ViewNodeKind::Row);
    // `gh pr checkout <n>` is `strings::checkout_command`, not a catalog
    // message.
    t.id(
        actions,
        "checkout",
        vbutton("gh pr checkout 385", ButtonLook::Default),
    );
    t.id(
        actions,
        "browser",
        vbutton("Open in browser", ButtonLook::Ghost),
    );
    t.arc()
}

/// A file link's card as `cards::blob` builds it: the path and lines, the
/// numbered snippet, "Show N more lines" and the line count.
fn preview_code() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(
        0,
        vcaption("crates/themes/src/theme.rs \u{b7} L40\u{2013}58"),
    );
    // A selection past line 1 carries its line numbers in the text.
    let rows = [
        "40  pub(crate) fn resolve(",
        "41      appearance: Appearance,",
        "42      colors: &ThemeColors,",
        "43      o: &ParlaOverrides,",
        "44  ) -> ParlaTokens {",
        "45      let d = LogoTokens::defaults(appearance);",
        "46      ParlaTokens {",
    ];
    t.add(
        0,
        ViewNodeKind::Code(CodeBlock {
            text: rows.join("\n"),
            language: Some("rust".into()),
            line_numbers: false,
            highlight: Some((1, 7)),
        }),
    );
    let footer = t.add(0, ViewNodeKind::Row);
    t.id(
        footer,
        "more-lines",
        vbutton("Show 10 more lines", ButtonLook::Default),
    );
    t.add(footer, vcaption("Rust \u{b7} 7 / 212 lines"));
    t.arc()
}

/// The commit card as `cards::commit` builds it.
fn preview_commit() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("northwind/parla \u{b7} commit c41e9b2"));
    t.add(
        0,
        vheading("fix(themes): darken light focus ring to #E44A14"),
    );
    t.add(
        0,
        vtext("mvidal committed 4 minutes ago \u{b7} +6 \u{2212}6 in 3 files"),
    );
    t.arc()
}

/// The workflow run card as `cards::run` builds it, with its two jobs.
fn preview_actions() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Actions \u{b7} ci.yml \u{b7} run #2048"));
    t.add(
        0,
        vheading("fix(themes): darken light focus ring to #E44A14"),
    );
    let head = t.add(0, ViewNodeKind::Row);
    t.add(head, vbadge("In progress", Tone::Warning));
    t.add(
        head,
        ViewNodeKind::Text(vec![
            vspan("\u{b7} 3m 12s"),
            vspan(" on "),
            vcode_span("fix/focus-ring"),
        ]),
    );
    for (name, state, tone, detail) in [
        ("build", "Success", Tone::Success, "1m 04s"),
        ("test", "In progress", Tone::Warning, "running"),
    ] {
        let job = t.add(0, ViewNodeKind::Row);
        t.add(job, vtext(name));
        t.add(job, vbadge(state, tone));
        t.add(job, vcaption(detail));
    }
    t.arc()
}

/// The sign-in callout the previewer shows before it can use the API.
fn preview_sign_in() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(
        0,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Not signed in to GitHub".into()),
            text: "Sign in with GitHub to preview links and post from the panel. \
                   Parla keeps the token in your system keychain."
                .into(),
        }),
    );
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "sign-in",
        vbutton("Sign in to GitHub", ButtonLook::Primary),
    );
    t.id(actions, "retry", vbutton("Retry", ButtonLook::Default));
    t.arc()
}

/// The GitHub side panel as the plugin draws it: the header, the title and
/// repository, then the tabs Conversation, Checks and Files. `markdown`
/// swaps the one-line description for one using every markdown node.
fn github_panel_tree(markdown: bool) -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vheading(GITHUB_PR_TITLE));
    t.add(0, vcaption("northwind/parla"));
    t.id(0, "menu-slot", ViewNodeKind::Column);
    let tabs = t.id(
        0,
        "tabs",
        ViewNodeKind::Tabs(vec![
            "Conversation 2".into(),
            "Checks 1".into(),
            "Files 14".into(),
        ]),
    );

    let conversation = t.add(tabs, ViewNodeKind::Column);
    if markdown {
        github_markdown_description(&mut t, conversation);
    } else {
        t.add(
            conversation,
            vtext("Moves the defaults to Parla Light and Parla Dark."),
        );
    }
    t.add(conversation, ViewNodeKind::Divider);
    for (login, when, body) in [
        (
            "atanaka",
            "commented 1 hour ago",
            "Darker than the brand orange, but it passes 3:1. Fine by me.",
        ),
        (
            "mvidal",
            "requested changes 19 minutes ago",
            "Please update the docs first.",
        ),
    ] {
        let who = t.add(conversation, ViewNodeKind::Row);
        t.add(
            who,
            ViewNodeKind::Avatar(client_plugin_view::AvatarBlock {
                name: login.into(),
                url: None,
            }),
        );
        t.add(who, vlabel(login));
        t.add(who, vcaption(when));
        t.add(conversation, vtext(body));
    }
    t.add(conversation, ViewNodeKind::Divider);
    let compose = t.id(conversation, "compose", ViewNodeKind::Column);
    let form = t.id(compose, "compose-form", ViewNodeKind::Form);
    t.id(
        form,
        "body",
        ViewNodeKind::Input(client_plugin_view::TextInput {
            label: "Reply".into(),
            value: String::new(),
            placeholder: Some("Write a reply".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(buttons, "reply", vbutton("Reply", ButtonLook::Primary));
    t.id(buttons, "approve", vbutton("Approve", ButtonLook::Default));
    t.id(
        buttons,
        "request-changes",
        vbutton("Request changes", ButtonLook::Default),
    );
    t.add(
        compose,
        vcaption("Posted as you through GitHub. Parla asks before each post."),
    );

    let checks = t.add(tabs, ViewNodeKind::Column);
    for (state, tone, name, detail) in [
        ("Failed", Tone::Danger, "clippy", "CI · 2m 10s"),
        ("Passed", Tone::Success, "build", "CI · 1m 4s"),
    ] {
        let row = t.add(checks, ViewNodeKind::Row);
        t.add(row, vbadge(state, tone));
        t.add(row, vtext(name));
        t.add(row, vcaption(detail));
    }

    let files = t.id(tabs, "files-pane", ViewNodeKind::Column);
    let picker = t.add(files, ViewNodeKind::Row);
    t.id(
        picker,
        "file-select",
        ViewNodeKind::Select(client_plugin_view::SelectInput {
            label: "File".into(),
            options: [
                "assets/themes/parla.json",
                "crates/settings/src/model.rs",
                "docs/design/README.md",
            ]
            .into_iter()
            .map(|path| client_plugin_view::Choice {
                value: path.into(),
                label: path.into(),
            })
            .collect(),
            value: Some("assets/themes/parla.json".into()),
        }),
    );
    t.id(
        picker,
        "file-prev",
        vbutton("Previous file", ButtonLook::Ghost),
    );
    t.id(picker, "file-next", vbutton("Next file", ButtonLook::Ghost));
    t.id(
        files,
        "viewed",
        ViewNodeKind::Diff(DiffBlock {
            split: false,
            title: Some("assets/themes/parla.json".into()),
            viewed: Some(false),
            hunks: vec![DiffHunk {
                header: "@@ -3,4 +3,5 @@ \"themes\": [".into(),
                notes: vec![DiffNote {
                    line: 6,
                    author: "atanaka".into(),
                    body: "Darker than the brand orange, but it passes 3:1. Fine by me.".into(),
                    when: "1 hour ago".into(),
                }],
                hidden_before: 0,
                lines: vec![
                    vdiff_line(DiffLineKind::Context, "    {"),
                    vdiff_line(DiffLineKind::Removed, "      \"name\": \"Paper\","),
                    vdiff_line(DiffLineKind::Added, "      \"name\": \"Parla Light\","),
                    vdiff_line(DiffLineKind::Context, "      \"appearance\": \"light\","),
                    vdiff_line(
                        DiffLineKind::Removed,
                        "        \"background\": \"#f7f4ecff\",",
                    ),
                    vdiff_line(
                        DiffLineKind::Added,
                        "        \"background\": \"#f8f7f5ff\",",
                    ),
                    vdiff_line(
                        DiffLineKind::Added,
                        "        \"border.focused\": \"#e44a14ff\",",
                    ),
                ],
            }],
        }),
    );
    t.arc_with_header(github_panel_header())
}

/// The title of the GitHub fixtures' pull request.
const GITHUB_PR_TITLE: &str = "Parla Light and Parla Dark as defaults";

/// State badge, number and branches: what every GitHub header starts with.
fn github_header_base() -> HeaderSpec {
    let item = |id: &str, label: &str, danger: bool, sep: bool| MenuItem {
        id: id.into(),
        label: label.into(),
        icon: None,
        danger,
        disabled: false,
        note: None,
        separator_before: sep,
    };
    HeaderSpec {
        badge: Some(BadgeBlock {
            text: "Open".into(),
            tone: Tone::Success,
        }),
        subtitle: vec![
            vspan("#385 \u{b7} "),
            vcode_span("themes/defaults"),
            vspan(" \u{2192} "),
            vcode_span("main"),
        ],
        actions: vec![],
        menu: vec![
            item("merge", "Merge", false, false),
            item("draft", "Convert to draft", false, false),
            item("rerun", "Re-run failed checks", false, false),
            item("copy-branch", "Copy branch name", false, false),
            item("close", "Close pull request", true, true),
        ],
        pop_out: None,
    }
}

fn github_icon_action(id: &str, label: &str, icon: &str) -> HeaderAction {
    HeaderAction {
        id: id.into(),
        label: label.into(),
        icon: Some(icon.into()),
        look: ButtonLook::Ghost,
        disabled: false,
        icon_only: true,
    }
}

/// The side panel's header: Open in browser, Pop out and the More menu.
fn github_panel_header() -> HeaderSpec {
    HeaderSpec {
        actions: vec![github_icon_action(
            "open-browser",
            "Open in browser",
            "external",
        )],
        pop_out: Some("open-window".into()),
        ..github_header_base()
    }
}

/// The repository card the GitHub plugin draws: the facts as one selectable
/// row, then the README, its start or the whole of it.
fn preview_repository(expanded: bool) -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    let list = t.id(
        0,
        "open",
        ViewNodeKind::List(client_plugin_view::ListBlock {
            selectable: true,
            load_more: false,
        }),
    );
    let body = t.add(list, ViewNodeKind::Column);
    t.add(body, vheading("northwind/parla"));
    t.add(body, vtext("A low-resource desktop chat client"));
    t.add(
        body,
        vcaption("1234 stars · 56 forks · Rust · updated 2 days ago"),
    );
    let topics = t.add(body, ViewNodeKind::Row);
    t.add(topics, vchip("chat"));
    t.add(topics, vchip("gpui"));
    t.add(topics, vchip("desktop"));
    t.add(0, ViewNodeKind::Divider);
    t.add(0, vheading("Parla"));
    t.add(
        0,
        vtext("Parla is a chat client that stays light on memory and CPU."),
    );
    if expanded {
        t.add(0, vheading("Install"));
        t.add(0, vtext("Build it from a checkout:"));
        t.add(
            0,
            ViewNodeKind::Code(CodeBlock {
                text: "mise install\nmise run build".into(),
                language: Some("sh".into()),
                line_numbers: false,
                highlight: None,
            }),
        );
        t.add(0, vheading("Licence"));
        t.add(0, vtext("MPL-2.0"));
    }
    let more = t.add(0, ViewNodeKind::Row);
    let label = if expanded { "Show less" } else { "Show more" };
    t.id(more, "readme", vbutton(label, ButtonLook::Ghost));
    t.arc()
}

/// A repository link and its card, with the README short or expanded.
fn plugin_link_preview_repo(name: &'static str, expanded: bool) -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(day, 1),
            "u2",
            "Have a look at github.com/northwind/parla",
        )],
    );
    s.plugin_previews = vec![PluginPreview {
        ts: at(day, 1),
        view: "repository",
        url: "https://github.com/northwind/parla",
        plugin: "GitHub",
        state: PluginPreviewState::Ready(preview_repository(expanded)),
    }];
    s
}

/// Four messages with preview cards: the last two are the PR and the code
/// view of the board, the earlier ones a commit/run pair and a sign-in card.
fn plugin_link_previews() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "plugin_link_previews",
        vec![
            from("C1", &at(day, 1), "u2", "gh can preview the links below"),
            from(
                "C1",
                &at(day + 60, 1),
                "u4",
                "Fixed in c41e9b2, CI is running",
            ),
            from(
                "C1",
                &at(day + 120, 1),
                "u3",
                "This is the loader we need to touch: src/theme.rs#L40-L58",
            ),
            from(
                "C1",
                &at(day + 180, 1),
                "u2",
                "Review please github.com/northwind/parla/pull/385",
            ),
        ],
    );
    let plugin = "GitHub";
    let preview = |ts: &str, view, url, state| PluginPreview {
        ts: ts.into(),
        view,
        url,
        plugin,
        state,
    };
    s.plugin_previews = vec![
        preview(
            &at(day, 1),
            "sign-in",
            "https://github.com/northwind/infra/pull/77",
            PluginPreviewState::Ready(preview_sign_in()),
        ),
        preview(
            &at(day + 60, 1),
            "commit",
            "https://github.com/northwind/parla/commit/c41e9b2",
            PluginPreviewState::Ready(preview_commit()),
        ),
        preview(
            &at(day + 60, 1),
            "actions",
            "https://github.com/northwind/parla/actions/runs/2048",
            PluginPreviewState::Ready(preview_actions()),
        ),
        preview(
            &at(day + 120, 1),
            "code",
            "https://github.com/northwind/parla/blob/main/crates/themes/src/theme.rs#L40-L58",
            PluginPreviewState::Ready(preview_code()),
        ),
        preview(
            &at(day + 180, 1),
            "pull-request",
            "https://github.com/northwind/parla/pull/385",
            PluginPreviewState::Ready(preview_pull_request()),
        ),
    ];
    s
}

/// The pull request card alone, for the shots with the pointer resting on it.
fn plugin_link_preview_hover() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "plugin_link_preview_hover",
        vec![from(
            "C1",
            &at(day, 1),
            "u2",
            "Review please github.com/northwind/parla/pull/385",
        )],
    );
    s.plugin_previews = vec![PluginPreview {
        ts: at(day, 1),
        view: "pull-request",
        url: "https://github.com/northwind/parla/pull/385",
        plugin: "GitHub",
        state: PluginPreviewState::Ready(preview_pull_request()),
    }];
    s
}

/// The Notion page card: kind, title, edit line, then Open in Notion and
/// Open panel.
fn notion_card_page() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Page"));
    t.add(0, vheading("Release checklist"));
    t.add(0, vtext("Edited 3 hours ago by Marta Vidal"));
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "open",
        vbutton("Open in Notion", ButtonLook::Default),
    );
    t.id(actions, "panel", vbutton("Open panel", ButtonLook::Default));
    t.arc()
}

/// The Notion database row card: the row's properties as chips.
fn notion_card_row() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Database row"));
    t.add(0, vheading("Fix focus ring contrast"));
    t.add(0, vtext("Edited 2 days ago"));
    let chips = t.add(0, ViewNodeKind::Row);
    t.add(chips, vchip("Status: In progress"));
    t.add(chips, vchip("Owner: Aiko Tanaka"));
    t.add(chips, vchip("Due: 2026-12-21"));
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "open",
        vbutton("Open in Notion", ButtonLook::Default),
    );
    t.id(actions, "panel", vbutton("Open panel", ButtonLook::Default));
    t.arc()
}

/// The card shown before the user adds an integration token.
fn notion_card_sign_in() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(
        0,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Notion needs an integration token".into()),
            text: "Add an internal integration token to preview Notion links. Parla keeps it \
                   in your system keychain."
                .into(),
        }),
    );
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "sign-in",
        vbutton("Add token", ButtonLook::Primary),
    );
    t.id(actions, "retry", vbutton("Retry", ButtonLook::Default));
    t.arc()
}

/// Three messages with Notion cards: page, database row and the signed-out
/// "Add token" card.
fn plugin_notion_previews() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "plugin_notion_previews",
        vec![
            from(
                "C1",
                &at(day, 1),
                "u2",
                "Checklist: notion.so/northwind/Release-checklist-0a1b2c3d4e5f60718293a4b5c6d7e8f9",
            ),
            from(
                "C1",
                &at(day + 60, 1),
                "u4",
                "Tracked in notion.so/1f2e3d4c5b6a79880a1b2c3d4e5f6071",
            ),
            from(
                "C1",
                &at(day + 120, 1),
                "u3",
                "And notion.so/northwind/Roadmap-9f8e7d6c5b4a39281706f5e4d3c2b1a0",
            ),
        ],
    );
    let preview = |ts: &str, url, tree| PluginPreview {
        ts: ts.into(),
        view: "notion",
        url,
        plugin: "Notion",
        state: PluginPreviewState::Ready(tree),
    };
    s.plugin_previews = vec![
        preview(
            &at(day, 1),
            "https://www.notion.so/northwind/Release-checklist-0a1b2c3d4e5f60718293a4b5c6d7e8f9",
            notion_card_page(),
        ),
        preview(
            &at(day + 60, 1),
            "https://www.notion.so/1f2e3d4c5b6a79880a1b2c3d4e5f6071",
            notion_card_row(),
        ),
        preview(
            &at(day + 120, 1),
            "https://www.notion.so/northwind/Roadmap-9f8e7d6c5b4a39281706f5e4d3c2b1a0",
            notion_card_sign_in(),
        ),
    ];
    s
}

/// The Notion page panel as `panel::page_panel` draws it. `confirm` swaps the
/// comment slot for its confirmation step.
fn notion_panel_tree(confirm: bool) -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.nodes[0].id = Some("page-panel".into());
    t.add(0, vcaption("Page"));
    t.add(0, vheading("Release checklist"));
    t.add(0, vtext("Edited 3 hours ago by Marta Vidal"));
    let top = t.add(0, ViewNodeKind::Row);
    t.id(top, "page-refresh", vbutton("Refresh", ButtonLook::Default));
    t.id(top, "open", vbutton("Open in Notion", ButtonLook::Default));
    // The confirm shot leaves the page body out so the confirmation and
    // its Post / Keep editing row fit in the window.
    if !confirm {
        t.add(0, vtext("Owner: Marta Vidal"));
        t.add(0, vtext("Status: In progress"));
        t.add(0, ViewNodeKind::Divider);
        t.add(0, vheading("Before the release"));
        t.add(0, vtext("\u{2022} Freeze the release branch"));
        t.add(0, vtext("\u{2022} Run the full test gate"));
        t.add(0, vtext("\u{25a1} Write the release notes"));
        t.add(0, vtext("\u{2713} Tag the beta"));
    }
    t.add(0, ViewNodeKind::Divider);
    t.add(0, vlabel("Comment"));
    let comment = t.id(0, "comment-slot", ViewNodeKind::Column);
    if confirm {
        t.add(
            comment,
            ViewNodeKind::Callout(CalloutBlock {
                tone: Tone::Warning,
                title: Some("Confirm".into()),
                text: "Post this comment on \"Release checklist\" as your integration?".into(),
            }),
        );
    }
    let form = t.id(
        comment,
        if confirm {
            "comment-confirm-form"
        } else {
            "comment-form"
        },
        ViewNodeKind::Form,
    );
    t.id(
        form,
        "comment-body",
        ViewNodeKind::Textarea(client_plugin_view::TextInput {
            label: "Comment".into(),
            value: if confirm {
                "Notes are ready, tagging the beta now.".into()
            } else {
                String::new()
            },
            placeholder: Some("Write a comment".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    if confirm {
        t.id(buttons, "comment-go", vbutton("Post", ButtonLook::Primary));
        t.id(
            buttons,
            "comment-back",
            vbutton("Keep editing", ButtonLook::Ghost),
        );
    } else {
        t.id(
            buttons,
            "comment-ask",
            vbutton("Comment", ButtonLook::Primary),
        );
        t.add(
            comment,
            vcaption("Written by your Notion integration, not by you."),
        );
    }
    t.arc()
}

fn plugin_notion_panel_named(name: &'static str, confirm: bool) -> Scenario {
    let mut s = general(
        name,
        vec![
            from(
                "C1",
                &at(T0 + DAY, 1),
                "u2",
                "Checklist: notion.so/northwind/Release-checklist-0a1b2c3d4e5f60718293a4b5c6d7e8f9",
            ),
            from(
                "C1",
                &at(T0 + DAY + 60, 1),
                "u3",
                "I will write the release notes today.",
            ),
        ],
    );
    s.plugin_panel = Some(PluginPanel {
        view: "page",
        plugin: "Notion",
        title: "Release checklist",
        subtitle: "Page",
        tree: Some(notion_panel_tree(confirm)),
        tab: 0,
        phase: PanelPhase::Ready,
    });
    s
}

/// The Notion page in a plugin panel beside the timeline.
fn plugin_notion_panel() -> Scenario {
    plugin_notion_panel_named("plugin_notion_panel", false)
}

/// The same panel on the confirmation step of a comment.
fn plugin_notion_panel_confirm() -> Scenario {
    plugin_notion_panel_named("plugin_notion_panel_confirm", true)
}

/// The Linear plugin's "Open in Linear" row, as `cards::open_button` draws it.
fn linear_open(t: &mut TreeBuilder) -> u32 {
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "open",
        vbutton("Open in Linear", ButtonLook::Default),
    );
    actions
}

fn linear_progress(t: &mut TreeBuilder, value: f32, label: &str) {
    t.add(
        0,
        ViewNodeKind::Progress(client_plugin_view::ProgressBlock {
            value: Some(value),
            label: Some(label.into()),
        }),
    );
}

/// The Linear issue card: team and identifier, title, state badge with
/// assignee and priority, labels, then Open in Linear and Open panel.
fn linear_card_issue() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Engineering \u{b7} ENG-142"));
    t.add(0, vheading("Fix focus ring contrast in dark theme"));
    let status = t.add(0, ViewNodeKind::Row);
    t.add(status, vbadge("In Progress", Tone::Info));
    t.add(
        status,
        vtext("Assigned to Aiko Tanaka \u{b7} Priority: High"),
    );
    let labels = t.add(0, ViewNodeKind::Row);
    t.add(labels, vchip("Design"));
    t.add(labels, vchip("Accessibility"));
    let actions = linear_open(&mut t);
    t.id(actions, "panel", vbutton("Open panel", ButtonLook::Default));
    t.arc()
}

/// The Linear project card: teams, name, status and lead, progress.
fn linear_card_project() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Engineering, Design \u{b7} project"));
    t.add(0, vheading("Accessible themes"));
    let status = t.add(0, ViewNodeKind::Row);
    t.add(status, vbadge("In progress", Tone::Info));
    t.add(status, vtext("Lead: Marc Vidal \u{b7} Target 2027-01-31"));
    linear_progress(&mut t, 0.6, "60% complete");
    linear_open(&mut t);
    t.arc()
}

/// The Linear cycle card: team and number, title, dates, progress.
fn linear_card_cycle() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vcaption("Engineering \u{b7} cycle 12"));
    t.add(0, vheading("Cycle 12"));
    t.add(0, vtext("2026-12-07 to 2026-12-21"));
    linear_progress(&mut t, 0.35, "35% complete");
    linear_open(&mut t);
    t.arc()
}

/// The card shown before the user adds an API key.
fn linear_card_sign_in() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(
        0,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Linear needs an API key".into()),
            text: "Add a personal API key to preview Linear links. Parla keeps it in your \
                   system keychain."
                .into(),
        }),
    );
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "sign-in",
        vbutton("Add API key", ButtonLook::Primary),
    );
    t.id(actions, "retry", vbutton("Retry", ButtonLook::Default));
    t.arc()
}

/// Four messages with Linear cards: issue, project, cycle and the signed-out
/// "Add API key" card.
fn plugin_linear_previews() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "plugin_linear_previews",
        vec![
            from(
                "C1",
                &at(day, 1),
                "u2",
                "Tracking: linear.app/northwind/issue/ENG-142",
            ),
            from(
                "C1",
                &at(day + 60, 1),
                "u4",
                "Part of linear.app/northwind/project/accessible-themes-1a2b3c",
            ),
            from(
                "C1",
                &at(day + 120, 1),
                "u3",
                "Planned in linear.app/northwind/team/ENG/cycle/12",
            ),
            from(
                "C1",
                &at(day + 180, 1),
                "u2",
                "And linear.app/northwind/issue/ENG-143",
            ),
        ],
    );
    let preview = |ts: &str, view, url, tree| PluginPreview {
        ts: ts.into(),
        view,
        url,
        plugin: "Linear",
        state: PluginPreviewState::Ready(tree),
    };
    s.plugin_previews = vec![
        preview(
            &at(day, 1),
            "issue",
            "https://linear.app/northwind/issue/ENG-142",
            linear_card_issue(),
        ),
        preview(
            &at(day + 60, 1),
            "project",
            "https://linear.app/northwind/project/accessible-themes-1a2b3c",
            linear_card_project(),
        ),
        preview(
            &at(day + 120, 1),
            "cycle",
            "https://linear.app/northwind/team/ENG/cycle/12",
            linear_card_cycle(),
        ),
        preview(
            &at(day + 180, 1),
            "issue",
            "https://linear.app/northwind/issue/ENG-143",
            linear_card_sign_in(),
        ),
    ];
    s
}

/// The Linear issue panel as `panel::issue` draws it. `confirm` swaps the
/// comment slot for its confirmation step.
fn linear_panel_tree(confirm: bool) -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.nodes[0].id = Some("issue".into());
    t.add(0, vcaption("Engineering \u{b7} ENG-142"));
    t.add(0, vheading("Fix focus ring contrast in dark theme"));
    let status = t.add(0, ViewNodeKind::Row);
    t.add(status, vbadge("In Progress", Tone::Info));
    t.add(
        status,
        vtext("Assigned to Aiko Tanaka \u{b7} Priority: High"),
    );
    let top = t.add(0, ViewNodeKind::Row);
    t.id(
        top,
        "issue-refresh",
        vbutton("Refresh", ButtonLook::Default),
    );
    t.id(top, "open", vbutton("Open in Linear", ButtonLook::Default));
    let labels = t.add(0, ViewNodeKind::Row);
    t.add(labels, vchip("Design"));
    t.add(labels, vchip("Accessibility"));
    // The confirm shot is an issue with no description or comments, so the
    // whole confirmation step fits in the panel.
    if !confirm {
        t.add(0, ViewNodeKind::Divider);
        t.add(
            0,
            vtext("The focus ring on the orange accent fails 3:1 against the dark surface."),
        );
        t.add(0, ViewNodeKind::Divider);
        t.add(0, vlabel("Comments"));
        t.add(0, vcaption("Marc Vidal \u{b7} 2026-12-10"));
        t.add(0, vtext("Reproduced on the composer and the sidebar."));
    }
    t.add(0, ViewNodeKind::Divider);
    let choice = |value: &str, label: &str| client_plugin_view::Choice {
        value: value.into(),
        label: label.into(),
    };
    let comment = t.id(0, "comment-slot", ViewNodeKind::Column);
    if confirm {
        t.add(
            comment,
            ViewNodeKind::Callout(CalloutBlock {
                tone: Tone::Warning,
                title: Some("Confirm".into()),
                text: "Post this comment on ENG-142 as you?".into(),
            }),
        );
    }
    let form = t.id(
        comment,
        if confirm {
            "comment-confirm-form"
        } else {
            "comment-form"
        },
        ViewNodeKind::Form,
    );
    t.id(
        form,
        "comment-body",
        ViewNodeKind::Textarea(client_plugin_view::TextInput {
            label: "Comment".into(),
            value: if confirm {
                "Verified on the new token, ring is 3.4:1.".into()
            } else {
                String::new()
            },
            placeholder: Some("Write a comment".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    if confirm {
        t.id(buttons, "comment-go", vbutton("Post", ButtonLook::Primary));
        t.id(
            buttons,
            "comment-back",
            vbutton("Keep editing", ButtonLook::Ghost),
        );
    } else {
        t.id(
            buttons,
            "comment-ask",
            vbutton("Comment", ButtonLook::Primary),
        );
        t.add(comment, vcaption("Written with your Linear account."));
    }
    let state = t.id(0, "state-slot", ViewNodeKind::Column);
    let form = t.id(state, "state-form", ViewNodeKind::Form);
    t.id(
        form,
        "state-pick",
        ViewNodeKind::Select(client_plugin_view::SelectInput {
            label: "Status".into(),
            options: vec![
                choice("s1", "Todo"),
                choice("s2", "In Progress"),
                choice("s3", "In Review"),
                choice("s4", "Done"),
            ],
            value: Some("s2".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(
        buttons,
        "state-ask",
        vbutton("Change status", ButtonLook::Primary),
    );
    let assignee = t.id(0, "assignee-slot", ViewNodeKind::Column);
    let form = t.id(assignee, "assignee-form", ViewNodeKind::Form);
    t.id(
        form,
        "assignee-pick",
        ViewNodeKind::Select(client_plugin_view::SelectInput {
            label: "Assignee".into(),
            options: vec![
                choice("none", "Unassigned"),
                choice("u1", "Aiko Tanaka"),
                choice("u2", "Marc Vidal"),
            ],
            value: Some("u1".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(
        buttons,
        "assignee-ask",
        vbutton("Change assignee", ButtonLook::Primary),
    );
    t.arc()
}

fn plugin_linear_panel_named(name: &'static str, confirm: bool) -> Scenario {
    let mut s = general(
        name,
        vec![
            from(
                "C1",
                &at(T0 + DAY, 1),
                "u2",
                "Tracking: linear.app/northwind/issue/ENG-142",
            ),
            from(
                "C1",
                &at(T0 + DAY + 60, 1),
                "u3",
                "I will pick up the ring colour today.",
            ),
        ],
    );
    s.plugin_panel = Some(PluginPanel {
        view: "issue",
        plugin: "Linear",
        title: "ENG-142 Fix focus ring contrast in dark theme",
        subtitle: "Engineering",
        tree: Some(linear_panel_tree(confirm)),
        tab: 0,
        phase: PanelPhase::Ready,
    });
    s
}

/// The Linear issue in a plugin panel beside the timeline.
fn plugin_linear_panel() -> Scenario {
    plugin_linear_panel_named("plugin_linear_panel", false)
}

/// The same panel on the confirmation step of a comment.
fn plugin_linear_panel_confirm() -> Scenario {
    plugin_linear_panel_named("plugin_linear_panel_confirm", true)
}

/// A link preview whose plugin has not answered yet: the skeleton with the
/// loading spinner beside it.
fn plugin_link_preview_loading() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "plugin_link_preview_loading",
        vec![from(
            "C1",
            &at(day, 1),
            "u2",
            "Review please github.com/northwind/parla/pull/385",
        )],
    );
    s.plugin_previews = vec![PluginPreview {
        ts: at(day, 1),
        view: "pull-request",
        url: "https://github.com/northwind/parla/pull/385",
        plugin: "GitHub",
        state: PluginPreviewState::Loading,
    }];
    s.spinner_shown = true;
    s
}

/// A Jira issue card as `plugins/client/jira/src/cards.rs` builds it: key
/// chip and status badge, the summary, the facts line, labels, the comment
/// count and Open panel / Open in browser.
fn jira_issue_card() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    let head = t.add(0, ViewNodeKind::Column);
    let key = t.add(head, ViewNodeKind::Row);
    t.add(key, vchip("PLAT-214"));
    t.add(key, vbadge("In Progress", Tone::Info));
    t.add(
        head,
        vheading("Focus ring fails 3:1 on the orange accent in dark mode"),
    );
    t.add(
        0,
        vcaption("Bug \u{b7} Priority High \u{b7} Assigned to Lena Ortiz"),
    );
    let labels = t.add(0, ViewNodeKind::Row);
    t.add(labels, vchip("accessibility"));
    t.add(labels, vchip("design-system"));
    t.add(0, vcaption("2 comments"));
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(
        actions,
        "open-panel",
        vbutton("Open panel", ButtonLook::Primary),
    );
    t.id(
        actions,
        "open",
        vbutton("Open in browser", ButtonLook::Ghost),
    );
    t.arc()
}

/// The card for a Jira link while nothing is signed in (cards.rs
/// `sign_in_card`): the warning callout and Sign in / Open in browser.
fn jira_sign_in_card() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(
        0,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Sign in to northwind.atlassian.net".into()),
            text: "Set up your Jira site, email and API token in Settings to preview \
                   issues from this Jira site."
                .into(),
        }),
    );
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(actions, "sign-in", vbutton("Sign in", ButtonLook::Primary));
    t.id(
        actions,
        "open",
        vbutton("Open in browser", ButtonLook::Ghost),
    );
    t.arc()
}

/// Two messages with Jira links: one loaded issue card and the sign-in card.
fn jira_preview_cards() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "jira_preview_cards",
        vec![
            from(
                "C1",
                &at(day, 1),
                "u2",
                "Can someone look at northwind.atlassian.net/browse/PLAT-214 before standup?",
            ),
            from(
                "C1",
                &at(day + 60, 1),
                "u3",
                "Same site, the follow-up is northwind.atlassian.net/browse/PLAT-230",
            ),
        ],
    );
    let plugin = "Jira";
    s.plugin_previews = vec![
        PluginPreview {
            ts: at(day, 1),
            view: "issue",
            url: "https://northwind.atlassian.net/browse/PLAT-214",
            plugin,
            state: PluginPreviewState::Ready(jira_issue_card()),
        },
        PluginPreview {
            ts: at(day + 60, 1),
            view: "sign-in",
            url: "https://northwind.atlassian.net/browse/PLAT-230",
            plugin,
            state: PluginPreviewState::Ready(jira_sign_in_card()),
        },
    ];
    s
}

/// An Excalidraw card as `plugins/client/excalidraw/src/cards.rs` builds it:
/// the title, the thumbnail of a shared drawing (when `thumb`), the caption
/// and Open in panel / Open in window / Open in browser.
fn excalidraw_card(title: &str, text: &str, thumb: bool) -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    let body = t.add(0, ViewNodeKind::Column);
    t.add(body, vlabel(title));
    if thumb {
        t.add(
            body,
            ViewNodeKind::Image(ImageBlock {
                src: "view:thumb".into(),
                alt: "Preview of the whiteboard".into(),
                width: None,
                height: None,
            }),
        );
    }
    t.add(body, vcaption(text));
    let actions = t.add(body, ViewNodeKind::Row);
    t.id(
        actions,
        "open-panel",
        vbutton("Open in panel", ButtonLook::Primary),
    );
    t.id(
        actions,
        "open-window",
        vbutton("Open in window", ButtonLook::Default),
    );
    t.id(
        actions,
        "open-browser",
        vbutton("Open in browser", ButtonLook::Ghost),
    );
    t.arc()
}

/// Two messages with Excalidraw links: a shared drawing with its thumbnail
/// and a live whiteboard room.
fn excalidraw_preview_cards() -> Scenario {
    let day = T0 + DAY;
    let mut s = general(
        "excalidraw_preview_cards",
        vec![
            from(
                "C1",
                &at(day, 1),
                "u2",
                "Here is the sketch of the new onboarding flow: https://excalidraw.com/#json=Qx7mZk2,AAECAwQFBgcICQoLDA0ODw",
            ),
            from(
                "C1",
                &at(day + 60, 1),
                "u3",
                "Let's go through it live: https://excalidraw.com/#room=0a1b2c3d4e5f6a7b8c9d,AAECAwQFBgcICQoLDA0ODw",
            ),
        ],
    );
    let plugin = "Excalidraw";
    s.plugin_previews = vec![
        PluginPreview {
            ts: at(day, 1),
            view: "snapshot",
            url: "https://excalidraw.com/#json=Qx7mZk2,AAECAwQFBgcICQoLDA0ODw",
            plugin,
            state: PluginPreviewState::Ready(excalidraw_card(
                "Shared whiteboard",
                "A drawing shared with an Excalidraw link.",
                true,
            )),
        },
        PluginPreview {
            ts: at(day + 60, 1),
            view: "room",
            url: "https://excalidraw.com/#room=0a1b2c3d4e5f6a7b8c9d,AAECAwQFBgcICQoLDA0ODw",
            plugin,
            state: PluginPreviewState::Ready(excalidraw_card(
                "Live whiteboard",
                "Anyone with this link can draw together in real time.",
                false,
            )),
        },
    ];
    s.plugin_pictures = vec![("snapshot", "thumb")];
    s
}

/// The Jira issue panel as `panel.rs` builds it: the head, facts, dates,
/// labels, description, comment count, Refresh / Open in browser, the move
/// picker and the comment form.
pub fn jira_issue_panel_tree() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.nodes[0].id = Some("panel-root".into());
    let head = t.add(0, ViewNodeKind::Column);
    let key = t.add(head, ViewNodeKind::Row);
    t.add(key, vchip("PLAT-214"));
    t.add(key, vbadge("In Progress", Tone::Info));
    t.add(
        head,
        vheading("Focus ring fails 3:1 on the orange accent in dark mode"),
    );
    t.add(
        0,
        vcaption("Bug \u{b7} Priority High \u{b7} Assigned to Lena Ortiz"),
    );
    t.add(0, vcaption("Reported by Marc Vidal"));
    t.add(0, vcaption("Created 2026-11-24"));
    t.add(0, vcaption("Updated 2026-12-02"));
    t.add(0, vcaption("Labels"));
    let labels = t.add(0, ViewNodeKind::Row);
    t.add(labels, vchip("accessibility"));
    t.add(labels, vchip("design-system"));
    t.add(0, ViewNodeKind::Divider);
    t.add(0, vheading("Description"));
    t.add(
        0,
        vtext(
            "The focus ring on the composer send button measures 2.4:1 against the \
             orange accent in Parla Dark.\n- Seen on macOS and Linux\n- Passes in the \
             light theme",
        ),
    );
    t.add(0, ViewNodeKind::Divider);
    t.add(0, vheading("2 comments"));
    t.add(0, vcaption("Marta Vidal, 2026-11-25 10:05"));
    t.add(
        0,
        vtext("Reproduced with the high-contrast overlay off.\nLooking at the ring token."),
    );
    t.add(0, vcaption("Lena Ortiz, 2026-12-02 16:40"));
    t.add(0, vtext("Fix is in review."));
    let actions = t.add(0, ViewNodeKind::Row);
    t.id(actions, "refresh", vbutton("Refresh", ButtonLook::Primary));
    t.id(
        actions,
        "open",
        vbutton("Open in browser", ButtonLook::Ghost),
    );
    t.add(0, ViewNodeKind::Divider);
    let choice = |value: &str, label: &str| client_plugin_view::Choice {
        value: value.into(),
        label: label.into(),
    };
    let move_slot = t.id(0, "move-slot", ViewNodeKind::Column);
    let move_form = t.id(move_slot, "move-form", ViewNodeKind::Form);
    t.id(
        move_form,
        "move-choice",
        ViewNodeKind::Select(client_plugin_view::SelectInput {
            label: "Move to".into(),
            options: vec![
                choice("31|To Do", "To Do"),
                choice("41|In Review", "In Review"),
                choice("51|Done", "Done"),
            ],
            value: Some("41|In Review".into()),
        }),
    );
    let move_row = t.add(move_form, ViewNodeKind::Row);
    t.id(move_row, "move-go", vbutton("Move", ButtonLook::Primary));
    let comment_slot = t.id(0, "comment-slot", ViewNodeKind::Column);
    let comment_form = t.id(comment_slot, "comment-form", ViewNodeKind::Form);
    t.id(
        comment_form,
        "comment-body",
        ViewNodeKind::Textarea(client_plugin_view::TextInput {
            label: "Comment".into(),
            value: "Reproduced on 1.8.2, the ring is also too thin.".into(),
            placeholder: Some("Write a comment".into()),
        }),
    );
    let comment_row = t.add(comment_form, ViewNodeKind::Row);
    t.id(
        comment_row,
        "comment-post",
        vbutton("Comment", ButtonLook::Primary),
    );
    t.add(
        comment_slot,
        vcaption("Comments are posted with your own Jira account."),
    );
    t.arc()
}

/// The Jira "New Jira issue" panel at its confirmation step (`create.rs`
/// `confirm`): the warning callout above the same fields, Create issue now
/// and Keep editing.
pub fn jira_create_confirm_tree() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.nodes[0].id = Some("create-panel".into());
    t.add(0, vheading("New Jira issue"));
    t.add(
        0,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Create this issue?".into()),
            text: "The issue is created in project PLAT as you.".into(),
        }),
    );
    // The confirm step shows the frozen values as text: only its two
    // buttons can be submitted.
    t.add(0, vlabel("Project"));
    t.add(0, vtext("PLAT"));
    t.add(0, vlabel("Issue type"));
    t.add(0, vtext("Bug"));
    t.add(0, vlabel("Summary"));
    t.add(
        0,
        vtext("Focus ring fails 3:1 on the orange accent in dark mode"),
    );
    t.add(0, vlabel("Description"));
    t.add(
        0,
        vtext(
            "Focus ring fails 3:1 on the orange accent in dark mode\n\n\
             https://example.test/archives/C1/p1700000000000100",
        ),
    );
    let form = t.id(0, "create-confirm-form", ViewNodeKind::Form);
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(
        buttons,
        "create-confirm",
        vbutton("Create issue now", ButtonLook::Primary),
    );
    t.id(
        buttons,
        "create-back",
        vbutton("Keep editing", ButtonLook::Ghost),
    );
    t.arc()
}

/// The same PR open in a plugin panel beside the timeline.
fn plugin_panel() -> Scenario {
    let mut s = general(
        "plugin_panel",
        vec![
            from(
                "C1",
                &at(T0 + DAY, 1),
                "u2",
                "Review please northwind/parla#385",
            ),
            from(
                "C1",
                &at(T0 + DAY + 60, 1),
                "u3",
                "Left a note on the tokens file, looks good otherwise.",
            ),
        ],
    );
    s.plugin_panel = Some(PluginPanel {
        view: "pull-request",
        plugin: "GitHub",
        title: GITHUB_PR_TITLE,
        subtitle: "",
        tree: Some(github_panel_tree(false)),
        tab: 2,
        phase: PanelPhase::Ready,
    });
    s
}

/// The PR panel before its first tree: the step the plugin reports sits above
/// the skeleton.
fn plugin_panel_loading() -> Scenario {
    plugin_panel_phase(
        "plugin_panel_loading",
        PanelPhase::Loading("Loading pull request #385…"),
    )
}

/// The same wait past five seconds: the row says the plugin is slow, with Cancel.
fn plugin_panel_slow() -> Scenario {
    plugin_panel_phase(
        "plugin_panel_slow",
        PanelPhase::Slow("Loading pull request #385…"),
    )
}

/// The plugin failed before it drew anything: the error with Retry.
fn plugin_panel_error() -> Scenario {
    plugin_panel_phase("plugin_panel_error", PanelPhase::Failed)
}

fn plugin_panel_phase(name: &'static str, phase: PanelPhase) -> Scenario {
    let mut s = plugin_panel();
    s.name = name;
    if let Some(panel) = s.plugin_panel.as_mut() {
        panel.phase = phase;
    }
    // The progress row's spinner shows only after its delay.
    s.spinner_shown = matches!(phase, PanelPhase::Loading(_) | PanelPhase::Slow(_));
    s
}

/// The PR panel on its Conversation tab: where a reply or a review is
/// written.
fn plugin_panel_conversation() -> Scenario {
    let mut s = general(
        "plugin_panel_conversation",
        vec![
            from(
                "C1",
                &at(T0 + DAY, 1),
                "u2",
                "Review please northwind/parla#385",
            ),
            from(
                "C1",
                &at(T0 + DAY + 60, 1),
                "u3",
                "Left a note on the tokens file, looks good otherwise.",
            ),
        ],
    );
    s.plugin_panel = Some(PluginPanel {
        view: "pull-request",
        plugin: "GitHub",
        title: GITHUB_PR_TITLE,
        subtitle: "",
        tree: Some(github_panel_tree(false)),
        tab: 0,
        phase: PanelPhase::Ready,
    });
    s
}

/// A markdown description as the plugin maps it to view nodes: a heading,
/// emphasis, inline code, a link, a list and a task list (text lines with
/// markers), a code block with a long line, a quote (a card) and a small
/// table whose cells wrap.
fn github_markdown_description(t: &mut TreeBuilder, parent: u32) {
    let bold = |s: &str| ViewSpan {
        bold: true,
        ..vspan(s)
    };
    let italic = |s: &str| ViewSpan {
        italic: true,
        ..vspan(s)
    };
    let link = |s: &str, url: &str| ViewSpan {
        link: Some(url.into()),
        ..vspan(s)
    };
    t.add(parent, vheading("Summary"));
    t.add(
        parent,
        ViewNodeKind::Text(vec![
            vspan("Makes "),
            bold("Parla Light"),
            vspan(" and "),
            bold("Parla Dark"),
            vspan(" the built-in defaults. The tokens come from "),
            vcode_span("parla.tokens.json"),
            vspan(", see "),
            link(
                "the design notes",
                "https://github.com/northwind/parla/blob/main/docs/design/README.md",
            ),
            vspan(". "),
            italic("No behaviour changes."),
        ]),
    );
    t.add(
        parent,
        vtext(
            "\u{2022} New theme files for both appearances\n\u{a0}\u{a0}\u{a0}\u{25e6} \
             checked in light and in dark\n1. Load the tokens",
        ),
    );
    t.add(
        parent,
        vtext("\u{2713} Tests added\n\u{25a1} Screenshots attached"),
    );
    t.add(
        parent,
        ViewNodeKind::Code(client_plugin_view::CodeBlock {
            text: "mise run test\nmise run test:visual -- plugin_panel plugin_panel_markdown \
                   plugin_panel_conversation --no-fail-fast"
                .into(),
            language: Some("shell".into()),
            line_numbers: false,
            highlight: None,
        }),
    );
    let quote = t.add(parent, ViewNodeKind::Card);
    t.add(
        quote,
        vtext("Darker than the brand orange, but it passes 3:1."),
    );
    t.add(
        parent,
        ViewNodeKind::Table(client_plugin_view::TableBlock {
            columns: vec!["Check".into(), "Result".into()],
            rows: vec![
                vec!["Contrast".into(), "Passes AA in both appearances".into()],
                vec![
                    "Visual baselines".into(),
                    "Two scenarios changed, both looked at in light and in dark".into(),
                ],
            ],
            selectable: false,
            load_more: false,
        }),
    );
}

/// The PR panel with a markdown description at the top of Conversation.
fn plugin_panel_markdown() -> Scenario {
    let mut s = general(
        "plugin_panel_markdown",
        vec![
            from(
                "C1",
                &at(T0 + DAY, 1),
                "u2",
                "Review please northwind/parla#385",
            ),
            from(
                "C1",
                &at(T0 + DAY + 60, 1),
                "u3",
                "Left a note on the tokens file, looks good otherwise.",
            ),
        ],
    );
    s.plugin_panel = Some(PluginPanel {
        view: "pull-request",
        plugin: "GitHub",
        title: GITHUB_PR_TITLE,
        subtitle: "",
        tree: Some(github_panel_tree(true)),
        tab: 0,
        phase: PanelPhase::Ready,
    });
    s
}

/// The GitHub plugin's "New issue" panel as the plugin draws it after
/// "Create issue from message": the repository picker with the message's
/// repositories, a field for another one, the title and the description
/// filled in from the message, and Create issue.
pub fn plugin_issue_form_tree() -> Arc<ViewTree> {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.nodes[0].id = Some("issue".into());
    t.add(0, vheading("New issue"));
    t.add(
        0,
        vcaption("Filled in from the message. Created as you through GitHub after a confirmation."),
    );
    let form = t.id(0, "issue-form", ViewNodeKind::Form);
    let repo = |value: &str| client_plugin_view::Choice {
        value: value.into(),
        label: value.into(),
    };
    t.id(
        form,
        "issue-repo",
        ViewNodeKind::Select(client_plugin_view::SelectInput {
            label: "Repository".into(),
            options: vec![repo("northwind/parla"), repo("northwind/infra")],
            value: Some("northwind/parla".into()),
        }),
    );
    t.id(
        form,
        "issue-repo-typed",
        ViewNodeKind::Input(client_plugin_view::TextInput {
            label: "Or another repository".into(),
            value: String::new(),
            placeholder: Some("owner/repo".into()),
        }),
    );
    t.id(
        form,
        "issue-title",
        ViewNodeKind::Input(client_plugin_view::TextInput {
            label: "Title".into(),
            value: "Focus ring fails 3:1 on the orange accent in dark mode".into(),
            placeholder: None,
        }),
    );
    t.id(
        form,
        "issue-body",
        ViewNodeKind::Textarea(client_plugin_view::TextInput {
            label: "Description".into(),
            value: "Focus ring fails 3:1 on the orange accent in dark mode\n\
                    Seen on the composer send button, see \
                    https://github.com/northwind/parla/pull/385\n\n\
                    https://example.test/archives/C1/p1700000000000100"
                .into(),
            placeholder: None,
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(
        buttons,
        "issue-create",
        vbutton("Create issue", ButtonLook::Primary),
    );
    t.id(
        buttons,
        "issue-cancel",
        vbutton("Cancel", ButtonLook::Ghost),
    );
    t.arc()
}

/// A generic plugin window with a file review, to cover what the component
/// draws: a tree with folders, hidden lines and an inline review note. This
/// is not the GitHub window (that is `github_pr_window_tree`), which lists
/// flat paths and hides no lines; it borrows its header and tabs.
/// `split_diff` draws the diffs side by side; `tree_collapsed` folds the
/// folders of the tree.
pub fn plugin_pr_files_tree(split_diff: bool, tree_collapsed: bool) -> Arc<ViewTree> {
    let (mut t, tabs) = github_window_builder("Files 3");
    for id in ["conversation", "commits", "checks"] {
        t.id(tabs, id, ViewNodeKind::Column);
    }
    let files = t.id(
        tabs,
        "files",
        ViewNodeKind::Split(SplitBlock {
            side_start: true,
            resizable: true,
        }),
    );
    // One Viewed mark per file, shown by the tree and its diff alike.
    let viewed_file = |name: &str| name == "parla.tokens.json";
    let entry =
        |label: &str, depth: u16, expandable: bool, expanded: bool, selected: bool| TreeEntry {
            label: label.into(),
            depth,
            expandable,
            expanded,
            selected,
            checked: (!expandable).then(|| viewed_file(label)),
            note: (!expandable).then(|| "+2 \u{2212}1".to_owned()),
        };
    // Main pane first, then the side pane (the tree, drawn at the start).
    let main = t.add(files, ViewNodeKind::Column);
    let open = !tree_collapsed;
    t.id(
        files,
        "tree",
        ViewNodeKind::Tree(TreeBlock {
            filter: Some("Filter files".into()),
            entries: if open {
                vec![
                    entry("crates", 0, true, true, false),
                    entry("themes", 1, true, true, false),
                    entry("metrics.rs", 2, false, false, true),
                    entry("lib.rs", 2, false, false, false),
                    entry("docs", 0, true, true, false),
                    entry("parla.tokens.json", 1, false, false, false),
                ]
            } else {
                vec![
                    entry("crates", 0, true, false, false),
                    entry("docs", 0, true, false, false),
                ]
            },
        }),
    );
    let hunk = |header: &str, hidden: u32, notes: Vec<DiffNote>| DiffHunk {
        header: header.into(),
        lines: vec![
            vdiff_line(
                DiffLineKind::Context,
                "pub const LAYOUT_PANE_MIN: Pixels = px(200.0);",
            ),
            vdiff_line(
                DiffLineKind::Removed,
                "pub const LAYOUT_PANE_STACK: Pixels = px(640.0);",
            ),
            vdiff_line(
                DiffLineKind::Added,
                "pub const LAYOUT_PANE_STACK: Pixels = px(720.0);",
            ),
            vdiff_line(
                DiffLineKind::Added,
                "pub const LAYOUT_PANE_MAX: Pixels = px(480.0);",
            ),
            vdiff_line(DiffLineKind::Context, ""),
        ],
        notes,
        hidden_before: hidden,
    };
    let note = DiffNote {
        line: 2,
        author: "ana".into(),
        body: "Is 720 enough for a split with a 480 side pane?".into(),
        when: "2 hours ago".into(),
    };
    for (ix, (path, hidden, notes)) in [
        ("crates/desktop/themes/src/metrics.rs", 24, vec![note]),
        ("docs/design/parla.tokens.json", 0, vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        t.id(
            main,
            &format!("diff-{ix}"),
            ViewNodeKind::Diff(DiffBlock {
                split: split_diff,
                hunks: vec![hunk("@@ -10,3 +10,4 @@ pub const LAYOUT", hidden, notes)],
                title: Some(path.into()),
                viewed: Some(path.rsplit('/').next().is_some_and(viewed_file)),
            }),
        );
    }
    github_diff_mode(&mut t, tabs, split_diff);
    t.arc_with_header(github_pr_window_header())
}

/// The header of the pull request window: state badge, copy and browser
/// icons, back to the side panel, Request changes and Approve, and the More
/// menu with the PR actions.
fn github_pr_window_header() -> HeaderSpec {
    let text_action = |id: &str, label: &str, look: ButtonLook| HeaderAction {
        id: id.into(),
        label: label.into(),
        icon: None,
        look,
        disabled: false,
        icon_only: false,
    };
    HeaderSpec {
        actions: vec![
            github_icon_action("copy-link", "Copy link", "link"),
            github_icon_action("open-browser", "Open in browser", "external"),
            github_icon_action("back", "Back to side panel", "panel-right"),
            text_action("request-changes", "Request changes", ButtonLook::Default),
            text_action("approve", "Approve", ButtonLook::Primary),
        ],
        ..github_header_base()
    }
}

/// The window up to its tab row: title, repository, menu slot and the four
/// tabs. Returns the builder and the tabs node.
fn github_window_builder(files: &str) -> (TreeBuilder, u32) {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vheading(GITHUB_PR_TITLE));
    t.add(0, vcaption("northwind/parla"));
    t.id(0, "menu-slot", ViewNodeKind::Column);
    let tabs = t.id(
        0,
        "tabs",
        ViewNodeKind::Tabs(vec![
            "Conversation".into(),
            "Commits".into(),
            "Checks 1".into(),
            files.into(),
        ]),
    );
    (t, tabs)
}

/// The Unified or Split control of the Files tab, drawn at the right end of
/// the tab row.
fn github_diff_mode(t: &mut TreeBuilder, tabs: u32, split_diff: bool) {
    t.id(
        tabs,
        "diff-mode",
        ViewNodeKind::Segmented(client_plugin_view::SelectInput {
            label: "Diff view".into(),
            options: vec![
                client_plugin_view::Choice {
                    value: "unified".into(),
                    label: "Unified".into(),
                },
                client_plugin_view::Choice {
                    value: "split".into(),
                    label: "Split".into(),
                },
            ],
            value: Some(if split_diff { "split" } else { "unified" }.into()),
        }),
    );
}

/// A value of the Conversation side column, its name above it.
fn github_pr_value_row(t: &mut TreeBuilder, parent: u32, name: &str, value: &str) {
    let column = t.add(parent, ViewNodeKind::Column);
    t.add(column, vcaption(name));
    t.add(column, vlabel(value));
}

/// The pull request window as the github plugin builds it: the four tabs
/// Conversation, Commits, Checks and Files, each with its body, and on Files the
/// diff view control at the right end of the tab row.
fn github_pr_window_tree(split_diff: bool, files_tab: bool) -> Arc<ViewTree> {
    let (mut t, tabs) = github_window_builder("Files 2");

    // Conversation: description and timeline beside the sidebar.
    let conversation = t.id(tabs, "conversation", ViewNodeKind::Column);
    let split = t.id(
        conversation,
        "conversation-split",
        ViewNodeKind::Split(SplitBlock {
            side_start: false,
            resizable: false,
        }),
    );
    let main = t.add(split, ViewNodeKind::Column);
    let side = t.add(split, ViewNodeKind::Column);
    t.add(
        main,
        vtext("Moves the defaults to Parla Light and Parla Dark."),
    );
    t.add(main, ViewNodeKind::Divider);
    for (login, review, when, body) in [
        (
            "atanaka",
            None,
            "1 hour ago",
            "Darker than the brand orange, but it passes 3:1. Fine by me.",
        ),
        (
            "mvidal",
            Some(("Changes requested", Tone::Danger)),
            "19 minutes ago",
            "Please update the docs first.",
        ),
    ] {
        let who = t.add(main, ViewNodeKind::Row);
        t.add(
            who,
            ViewNodeKind::Avatar(client_plugin_view::AvatarBlock {
                name: login.into(),
                url: None,
            }),
        );
        t.add(who, vlabel(login));
        if let Some((text, tone)) = review {
            t.add(who, vbadge(text, tone));
        }
        t.add(who, vcaption(when));
        t.add(main, vtext(body));
    }
    t.add(main, ViewNodeKind::Divider);
    t.add(
        main,
        ViewNodeKind::Callout(CalloutBlock {
            tone: Tone::Warning,
            title: Some("Merging is blocked".into()),
            text: "Not ready to merge".into(),
        }),
    );
    t.id(
        main,
        "banner-merge",
        ViewNodeKind::Button(client_plugin_view::ButtonBlock {
            label: "Merge".into(),
            look: ButtonLook::Default,
            disabled: true,
        }),
    );
    t.add(main, ViewNodeKind::Divider);
    let compose = t.id(main, "compose", ViewNodeKind::Column);
    let form = t.id(compose, "compose-form", ViewNodeKind::Form);
    t.id(
        form,
        "body",
        ViewNodeKind::Input(client_plugin_view::TextInput {
            label: "Reply".into(),
            value: String::new(),
            placeholder: Some("Write a reply".into()),
        }),
    );
    let buttons = t.add(form, ViewNodeKind::Row);
    t.id(buttons, "reply", vbutton("Reply", ButtonLook::Primary));
    t.id(buttons, "approve", vbutton("Approve", ButtonLook::Default));
    t.id(
        buttons,
        "request-changes",
        vbutton("Request changes", ButtonLook::Default),
    );
    t.add(
        compose,
        vcaption("Posted as you through GitHub. Parla asks before each post."),
    );
    github_pr_value_row(&mut t, side, "Reviewers", "mvidal");
    github_pr_value_row(&mut t, side, "Labels", "design, themes");
    github_pr_value_row(&mut t, side, "Milestone", "0.7");

    // Commits: a heading per day, then a row per commit.
    let commits = t.id(tabs, "commits", ViewNodeKind::Column);
    t.add(commits, vlabel("2026-03-03"));
    for (status, tone, message, author, sha) in [
        (
            "Passed",
            Tone::Success,
            "Tune the dark theme contrast",
            "atanaka",
            "9f3c2a1",
        ),
        (
            "Failed",
            Tone::Danger,
            "Raise the stacked pane width",
            "mvidal",
            "41be07d",
        ),
    ] {
        let row = t.add(commits, ViewNodeKind::Row);
        t.add(
            row,
            ViewNodeKind::Badge(BadgeBlock {
                text: status.into(),
                tone,
            }),
        );
        t.add(row, vlabel(message));
        t.add(row, vcaption(author));
        t.add(
            row,
            ViewNodeKind::Text(vec![ViewSpan {
                code: true,
                ..vspan(sha)
            }]),
        );
        t.id(
            row,
            &format!("copy-{sha}"),
            vbutton("Copy", ButtonLook::Ghost),
        );
    }

    // Checks: the picked check's steps and annotations beside the list.
    let checks = t.id(tabs, "checks", ViewNodeKind::Column);
    let csplit = t.id(
        checks,
        "checks-split",
        ViewNodeKind::Split(SplitBlock {
            side_start: true,
            resizable: false,
        }),
    );
    let cmain = t.add(csplit, ViewNodeKind::Column);
    let cside = t.id(
        csplit,
        "checks-list",
        ViewNodeKind::List(client_plugin_view::ListBlock {
            selectable: true,
            load_more: false,
        }),
    );
    t.add(cmain, vlabel("test (ubuntu-latest)"));
    t.add(cmain, vlabel("Steps"));
    for (status, tone, name) in [
        ("Passed", Tone::Success, "Set up job"),
        ("Failed", Tone::Danger, "Run cargo nextest"),
        ("Skipped", Tone::Muted, "Upload report"),
    ] {
        let row = t.add(cmain, ViewNodeKind::Row);
        t.add(
            row,
            ViewNodeKind::Badge(BadgeBlock {
                text: status.into(),
                tone,
            }),
        );
        t.add(row, vtext(name));
    }
    t.add(cmain, vlabel("Annotations"));
    t.add(
        cmain,
        ViewNodeKind::Code(CodeBlock {
            text: "failure crates/desktop/themes/src/metrics.rs:42\n\
                   assertion failed: LAYOUT_PANE_STACK >= LAYOUT_PANE_MIN"
                .into(),
            language: None,
            line_numbers: false,
            highlight: None,
        }),
    );
    t.id(
        cmain,
        "rerun-job",
        vbutton("Re-run job", ButtonLook::Default),
    );
    for (status, tone, name) in [
        ("Failed", Tone::Danger, "test (ubuntu-latest)"),
        ("Passed", Tone::Success, "lint"),
    ] {
        let row = t.add(cside, ViewNodeKind::Row);
        t.add(
            row,
            ViewNodeKind::Badge(BadgeBlock {
                text: status.into(),
                tone,
            }),
        );
        t.add(row, vlabel(name));
    }

    // Files: the tree beside one diff per file.
    let files_column = t.id(tabs, "files-column", ViewNodeKind::Column);
    let files = t.id(
        files_column,
        "files",
        ViewNodeKind::Split(SplitBlock {
            side_start: true,
            resizable: true,
        }),
    );
    let fmain = t.add(files, ViewNodeKind::Column);
    let entry = |label: &str, selected: bool, viewed: bool| TreeEntry {
        label: label.into(),
        depth: 0,
        expandable: false,
        expanded: false,
        selected,
        checked: Some(viewed),
        note: Some("+1 \u{2212}1".to_owned()),
    };
    t.id(
        files,
        "tree",
        ViewNodeKind::Tree(TreeBlock {
            filter: Some("Filter files".into()),
            entries: vec![
                entry("crates/desktop/themes/src/metrics.rs", true, false),
                entry("docs/design/parla.tokens.json", false, true),
            ],
        }),
    );
    for (ix, path) in [
        "crates/desktop/themes/src/metrics.rs",
        "docs/design/parla.tokens.json",
    ]
    .into_iter()
    .enumerate()
    {
        t.id(
            fmain,
            &format!("diff-{ix}"),
            ViewNodeKind::Diff(DiffBlock {
                split: split_diff,
                hunks: vec![DiffHunk {
                    header: "@@ -10,3 +10,3 @@ pub const LAYOUT".into(),
                    lines: vec![
                        vdiff_line(
                            DiffLineKind::Context,
                            "pub const LAYOUT_PANE_MIN: Pixels = px(200.0);",
                        ),
                        vdiff_line(
                            DiffLineKind::Removed,
                            "pub const LAYOUT_PANE_STACK: Pixels = px(640.0);",
                        ),
                        vdiff_line(
                            DiffLineKind::Added,
                            "pub const LAYOUT_PANE_STACK: Pixels = px(720.0);",
                        ),
                        vdiff_line(DiffLineKind::Context, ""),
                    ],
                    notes: vec![],
                    hidden_before: 0,
                }],
                title: Some(path.into()),
                viewed: Some(ix == 1),
            }),
        );
    }

    if files_tab {
        github_diff_mode(&mut t, tabs, split_diff);
    }
    // The window's Merge is off while the banner says why.
    let mut header = github_pr_window_header();
    for item in header.menu.iter_mut().filter(|item| item.id == "merge") {
        item.disabled = true;
        item.note = Some("Not ready to merge".into());
    }
    t.arc_with_header(header)
}

/// The window's Files tab (tab 3).
pub fn github_pr_window_files_tree() -> Arc<ViewTree> {
    github_pr_window_tree(false, true)
}

/// The window's Conversation tab with the More menu open (tab 0; the test
/// opens the menu).
pub fn github_pr_window_conversation_tree() -> Arc<ViewTree> {
    github_pr_window_tree(false, false)
}

/// The window's Commits tab (tab 1).
pub fn github_pr_window_commits_tree() -> Arc<ViewTree> {
    github_pr_window_tree(false, false)
}

/// The window's Checks tab (tab 2).
pub fn github_pr_window_checks_tree() -> Arc<ViewTree> {
    github_pr_window_tree(false, false)
}

/// Opened with unread messages: a day divider per day and the "New" divider
/// above the first message after the read marker.
fn timeline_unread_divider() -> Scenario {
    let yesterday = T0 + DAY;
    let today = T0 + 2 * DAY;
    let p = base();
    let mut c = conv("C1", "general");
    c.unread = true;
    c.last_read = Some(ts(&at(today, 1)));
    p.add_conversation(c);
    p.add_messages(
        &cid("C1"),
        vec![
            from("C1", &at(yesterday, 1), "u2", "Release branch is cut."),
            from(
                "C1",
                &at(yesterday + 600, 1),
                "u3",
                "Changelog looks good to me.",
            ),
            from(
                "C1",
                &at(today, 1),
                "u2",
                "Morning. Tagging the release now.",
            ),
            from("C1", &at(today + 900, 1), "u3", "Tag is up, CI is running."),
            from("C1", &at(today + 1_500, 1), "u4", "Packages are building."),
        ],
    );
    let mut s = scenario("timeline_unread_divider", p);
    s.open = Some(cid("C1"));
    s
}

/// The "Jump to a date" menu open under the day divider of the first day.
fn timeline_date_menu() -> Scenario {
    let yesterday = T0 + DAY;
    let today = T0 + 2 * DAY;
    let p = base();
    p.add_conversation(conv("C1", "general"));
    p.add_messages(
        &cid("C1"),
        vec![
            from("C1", &at(yesterday, 1), "u2", "Release branch is cut."),
            from(
                "C1",
                &at(yesterday + 600, 1),
                "u3",
                "Changelog looks good to me.",
            ),
            from(
                "C1",
                &at(today, 1),
                "u2",
                "Morning. Tagging the release now.",
            ),
        ],
    );
    let mut s = scenario("timeline_date_menu", p);
    s.open = Some(cid("C1"));
    s.date_menu = Some(ts(&at(yesterday, 1)));
    s
}

fn text(s: &str, bold: bool, italic: bool, strike: bool) -> Inline {
    Inline::Text {
        text: Arc::from(s),
        style: Style {
            bold,
            italic,
            strike,
            underline: false,
        },
    }
}

/// A message whose formatting was parsed from provider markup (the scenario
/// stands in for the provider's parser with ready-made rich text).
fn formatted(c: &str, t: &str, author: &str, plain: &str, inlines: Vec<Inline>) -> Message {
    let mut m = from(c, t, author, plain);
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![Block::Paragraph(inlines)]),
    }));
    m
}

/// Messages that carry only formatted text: styles, code, a mention, a channel
/// link, a labelled link and emoji, plus a custom emoji reaction.
fn timeline_markup() -> Scenario {
    let p = base();
    p.add_conversation(conv("C1", "general"));
    p.add_custom_emoji(CustomEmoji {
        shortcode: Arc::from("solved"),
        image: ImageRef::Provider(RemoteUrl(Arc::from("https://example.invalid/solved.png"))),
    });
    let mut m1 = formatted(
        "C1",
        &at(T0, 1),
        "u2",
        "*bold* _italic_ ~old~ underlined `code`",
        vec![
            text("bold", true, false, false),
            text(" ", false, false, false),
            text("italic", false, true, false),
            text(" ", false, false, false),
            text("old", false, false, true),
            text(" ", false, false, false),
            Inline::Text {
                text: Arc::from("underlined"),
                style: Style {
                    underline: true,
                    ..Style::default()
                },
            },
            text(" ", false, false, false),
            Inline::Code(Arc::from("code")),
        ],
    );
    m1.reactions = Arc::from([
        reaction("tada", "\u{1F389}", &["u3"]),
        Reaction {
            emoji: EmojiRef {
                shortcode: Arc::from("solved"),
                unicode: None,
                skin_tone: None,
            },
            count: 1,
            users: Arc::from([uid("u4")]),
            me: false,
        },
    ]);
    let m2 = formatted(
        "C1",
        &at(T0 + 60, 1),
        "u3",
        "<@u2> see <#C1|general>",
        vec![
            Inline::User {
                id: uid("u2"),
                label: None,
            },
            text(" see ", false, false, false),
            Inline::Conversation {
                id: cid("C1"),
                label: Some(Arc::from("general")),
            },
            text(" and ", false, false, false),
            Inline::Link {
                url: Arc::from("https://example.com/p/1"),
                label: Some(Arc::from("link")),
                style: Style::default(),
            },
            text(" ", false, false, false),
            Inline::Emoji(emoji("tada", "\u{1F389}")),
            text(" ", false, false, false),
            Inline::Emoji(EmojiRef {
                shortcode: Arc::from("solved"),
                unicode: None,
                skin_tone: None,
            }),
        ],
    );
    p.add_messages(&cid("C1"), vec![m1, m2]);
    let mut s = scenario("timeline_markup", p);
    s.open = Some(cid("C1"));
    s
}

/// A message with styled text, inline code, a mention, a link and an
/// emoji: the message whose text the `message_selection` shot drags over.
fn message_selection() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let p = base();
    p.add_conversation(conv("C1", "general"));
    let body = "Release notes: run `mise run build` first";
    let m = formatted(
        "C1",
        &at(T0, 1),
        "u2",
        body,
        vec![
            text("Release notes", true, false, false),
            t(": run "),
            Inline::Code(Arc::from("mise run build")),
            t(" before you tag, then ask "),
            Inline::User {
                id: uid("u3"),
                label: None,
            },
            t(" to check the "),
            Inline::Link {
                url: Arc::from("https://example.com/checklist"),
                label: Some(Arc::from("release checklist")),
                style: Style::default(),
            },
            t(". The update goes out on Monday morning, so finish it by Friday "),
            Inline::Emoji(emoji("tada", "\u{1F389}")),
            Inline::LineBreak,
            t("The next one is in two weeks."),
        ],
    );
    let next = from("C1", &at(T0 + 60, 1), "u3", "On it.");
    p.add_messages(&cid("C1"), vec![m, next]);
    let mut s = scenario("message_selection", p);
    s.open = Some(cid("C1"));
    s
}

/// A bot alert as the provider parser yields it: a pretext line, then an
/// attachment card with a colour bar, paragraphs separated by one blank line
/// and compact fields.
fn timeline_bot_alert() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let br = || Inline::LineBreak;
    let card = domain::Card {
        color: Some(0xa30200),
        author: None,
        title: Some(text("High error rate on checkout", true, false, false)),
        body: vec![
            Block::Paragraph(vec![t("Error rate is 7.2% over the last 5 minutes.")]),
            Block::Paragraph(vec![
                t("Top error: payment gateway timeout"),
                br(),
                t("Started at 10:42 UTC"),
            ]),
        ],
        fields: vec![
            (Arc::from("Service"), vec![t("checkout-api")]),
            (Arc::from("Environment"), vec![t("production")]),
            (Arc::from("Severity"), vec![t("critical")]),
        ],
        image: None,
        thumb: None,
        footer: Some(vec![t("Alert rule: checkout error budget")]),
    };
    let mut alert = from("C1", &at(T0 + 60, 1), "u5", "High error rate on checkout");
    alert.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![t("Alert firing for checkout")]),
            Block::Card(card),
        ]),
    }));
    let follow = from("C1", &at(T0 + 300, 1), "u2", "On it, checking the gateway.");
    let s = general("timeline_bot_alert", vec![alert, follow]);
    let mut bot = member("u5", "Alert Bot");
    bot.is_bot = true;
    s.provider.add_member(bot);
    s
}

fn chart(
    title: &str,
    kind: domain::ChartKind,
    categories: &[&str],
    series: &[(&str, &[Option<f64>])],
) -> domain::Chart {
    domain::Chart {
        title: title.into(),
        kind,
        categories: categories.iter().map(|c| Arc::from(*c)).collect(),
        series: series
            .iter()
            .map(|(name, values)| domain::ChartSeries {
                name: Arc::from(*name),
                values: values.to_vec(),
            })
            .collect(),
        x_label: None,
        y_label: None,
    }
}

fn column(share: u8, blocks: Vec<Block>) -> domain::Column {
    domain::Column {
        share,
        align: domain::ColumnAlign::Start,
        blocks,
    }
}

fn report(name: &'static str, blocks: Vec<Block>) -> Scenario {
    let mut m = from("C1", &at(T0 + 60, 1), "u5", "Weekly report");
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(blocks),
    }));
    let s = general(name, vec![m]);
    let mut bot = member("u5", "Report Bot");
    bot.is_bot = true;
    s.provider.add_member(bot);
    s
}

/// A code block with links in it, syntax colours around one of them.
fn timeline_code_links() -> Scenario {
    let code = "// lunch order for Friday\n\
                let menu = \"the soup menu\";\n\
                let reply_to = \"lunch@example.test\"; // by noon\n\
                let form = \"https://example.test/lunch/order\";";
    let link = |shown: &str, url: &str| {
        let at = code.find(shown).unwrap_or(0);
        domain::CodeLink {
            range: at..at + shown.len(),
            url: url.into(),
        }
    };
    report(
        "timeline_code_links",
        vec![Block::Code {
            lang: Some("rust".into()),
            text: code.into(),
            links: Arc::from(vec![
                link("the soup menu", "https://example.test/lunch/menu"),
                link("lunch@example.test", "mailto:lunch@example.test"),
                link(
                    "https://example.test/lunch/order",
                    "https://example.test/lunch/order",
                ),
            ]),
        }],
    )
}

/// An app's report: a line chart with a column of text next to it,
/// and a block Parla does not know.
fn timeline_report() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let b = |s: &str| text(s, true, false, false);
    let weeks: Vec<String> = (1..=12).map(|w| format!("Week {w}")).collect();
    let weeks: Vec<&str> = weeks.iter().map(String::as_str).collect();
    let visitors = [
        21.0, 16.5, 19.0, 14.0, 25.5, 22.0, 17.0, 28.5, 20.0, 26.0, 18.5, 23.0,
    ]
    .map(Some);
    let mut returns = [
        6.0, 11.0, 8.5, 13.0, 9.0, 15.0, 12.0, 0.0, 0.0, 17.0, 10.0, 14.0,
    ]
    .map(Some);
    returns[7] = None;
    returns[8] = None;
    let mut lines = chart(
        "Library visits and returns",
        domain::ChartKind::Line,
        &weeks,
        &[("Visitors", &visitors), ("Returns", &returns)],
    );
    lines.x_label = Some("Week".into());
    lines.y_label = Some("Count".into());
    report(
        "timeline_report",
        vec![
            Block::Columns(domain::Columns {
                label: None,
                lines: domain::GridLines::None,
                rows: vec![vec![
                    column(3, vec![Block::Chart(Arc::new(lines))]),
                    column(
                        1,
                        vec![
                            Block::Paragraph(vec![b("Collection notes")]),
                            Block::Paragraph(vec![t("Poetry circle, Friday at 18:30")]),
                            Block::Paragraph(vec![t("Children's hour, Saturday at 10:00")]),
                        ],
                    ),
                ]],
            }),
            Block::Unsupported {
                fallback: "Summer reading preview".into(),
            },
        ],
    )
}

/// Bars, with negative values, next to areas.
fn timeline_charts() -> Scenario {
    let bars = chart(
        "Change by team",
        domain::ChartKind::Bar,
        &["Design", "Search", "Mobile", "Server"],
        &[
            ("June", &[Some(6.0), Some(-3.0), Some(9.0), Some(4.0)]),
            ("July", &[Some(8.0), Some(2.0), Some(-1.0), Some(7.0)]),
        ],
    );
    let areas = chart(
        "Storage in GB",
        domain::ChartKind::Area,
        &["Mon", "Tue", "Wed", "Thu", "Fri"],
        &[
            ("Files", &[1.2, 1.5, 1.9, 1.8, 2.4].map(Some)),
            ("Clips", &[0.4, 0.6, 0.5, 0.9, 1.1].map(Some)),
        ],
    );
    let half = |c| column(1, vec![Block::Chart(Arc::new(c))]);
    report(
        "timeline_charts",
        vec![Block::Columns(domain::Columns {
            label: None,
            lines: domain::GridLines::None,
            rows: vec![vec![half(bars), half(areas)]],
        })],
    )
}

/// Boxed tiles next to each other, and a pie.
fn timeline_report_tiles() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let b = |s: &str| text(s, true, false, false);
    let tile = |title: &str, sub: &str, body: &str| domain::Tile {
        picture: None,
        title: vec![b(title)],
        subtitle: vec![t(sub)],
        body: vec![Block::Paragraph(vec![t(body)])],
    };
    let pie = chart(
        "Loans by collection",
        domain::ChartKind::Pie,
        &["Fiction", "History", "Science", "Poetry"],
        &[("Loans", &[31.0, 24.0, 13.0, 6.0].map(Some))],
    );
    report(
        "timeline_report_tiles",
        vec![
            Block::Tiles(vec![
                tile("Fiction", "31 loans", "Book club meets on Thursday."),
                tile("History", "24 loans", "Local archives open on Sunday."),
            ]),
            Block::Chart(Arc::new(pie)),
        ],
    )
}

/// An app message as the provider yields it: the app's own picture, and a card
/// whose title is a link.
fn timeline_app_card() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let link = |url: &str, label: &str| Inline::Link {
        url: Arc::from(url),
        label: Some(Arc::from(label)),
        style: Style::default(),
    };
    let card = domain::Card {
        color: Some(0x6f42c1),
        author: None,
        title: Some(link(
            "https://git.example.test/acme/infra/pull/42",
            "#42 Update renew-tokens/prod.tfvars.json",
        )),
        body: vec![Block::Paragraph(vec![link(
            "https://git.example.test/acme/infra",
            "acme/infra",
        )])],
        fields: Vec::new(),
        image: None,
        thumb: None,
        footer: None,
    };
    let mut m = from("C1", &at(T0 + 60, 1), "u5", "Pull request merged");
    m.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![
                t("Pull request merged by "),
                link("https://git.example.test/apps/ci", "infra-bot[bot]"),
            ]),
            Block::Card(card),
        ]),
    }));
    let mut s = general("timeline_app_card", vec![m]);
    // Installs the stage's picture fetcher.
    s.images_inline = true;
    let mut app = member("u5", "Code Host");
    app.is_bot = true;
    let url = ImageRef::Web(Arc::from("https://avatars.example.test/edge-codehost.png"));
    app.avatar = domain::Avatar::new(Some(url.clone()), Some(url));
    s.provider.add_member(app);
    s
}

/// A conversation with collapsed previews: an image file as a click-to-show
/// card, and a bot alert whose card waits behind "Show previews".
fn timeline_previews_collapsed() -> Scenario {
    let t = |s: &str| text(s, false, false, false);
    let card = domain::Card {
        color: Some(0xa30200),
        author: None,
        title: Some(text("High error rate on checkout", true, false, false)),
        body: vec![Block::Paragraph(vec![t(
            "Error rate is 7.2% over the last 5 minutes.",
        )])],
        fields: Vec::new(),
        image: None,
        thumb: None,
        footer: None,
    };
    let mut alert = from("C1", &at(T0 + 60, 1), "u5", "High error rate on checkout");
    alert.ext = ProviderExt::new(RichExt(RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![t("Alert firing for checkout")]),
            Block::Card(card),
        ]),
    }));
    let mut image = from("C1", &at(T0, 1), "u2", "Screenshot attached.");
    image.files = Arc::from([file(
        "F1",
        "screenshot.png",
        "image/png",
        48_000,
        FileKind::Image,
    )]);
    let mut s = general("timeline_previews_collapsed", vec![image, alert]);
    let mut bot = member("u5", "Alert Bot");
    bot.is_bot = true;
    s.provider.add_member(bot);
    s.previews_collapsed = vec![cid("C1")];
    s
}

/// A channel shared with other organisations: the globe after its name in the
/// sidebar and the header, and the organisation (or "External") after the name
/// of each author from another organisation.
fn shared_channel() -> Scenario {
    let p = base();
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(domain::test_support::external_conv("C2", "partners"));
    p.add_member(domain::test_support::external_member(
        "u8",
        "Dana Whitfield",
        // A long name, so the label's truncation is covered.
        Some("Northwind Traders International Holdings and Partners Group"),
    ));
    p.add_member(domain::test_support::external_member(
        "u9",
        "Eli Moreno",
        None,
    ));
    p.add_messages(
        &cid("C2"),
        vec![
            from("C2", &at(T0 + 10, 1), "u2", "Welcome, both of you."),
            from("C2", &at(T0 + 70, 1), "u8", "Thanks, glad to be here."),
            from("C2", &at(T0 + 400, 1), "u9", "The contract draft is ready."),
        ],
    );
    let mut s = scenario("shared_channel", p);
    s.open = Some(cid("C2"));
    s
}

/// A provider's system line (no author) between two people's messages: it has
/// no header or avatar and reads in the muted text colour.
fn timeline_system_line() -> Scenario {
    let first = from("C1", &at(T0 + 10, 1), "u2", "Dialling in now.");
    let mut notice = from("C1", &at(T0 + 60, 1), "u2", "Alice started a call");
    notice.author = None;
    notice.notice = true;
    let reply = from("C1", &at(T0 + 120, 1), "u3", "Joining.");
    general("timeline_system_line", vec![first, notice, reply])
}

fn timeline_states() -> Scenario {
    let mut pending = from("C1", &at(T0 + 10, 1), SELF, "Sending this one right now");
    pending.state = DeliveryState::Pending;
    pending.client_msg_id = Some(cmid("pending-1"));
    let mut failed = from("C1", &at(T0 + 20, 1), SELF, "This one could not be sent");
    failed.state = DeliveryState::Failed("network error".into());
    failed.client_msg_id = Some(cmid("failed-1"));
    let mut deleted = from("C1", &at(T0 + 5, 1), "u2", "");
    deleted.plain = Arc::from("");
    general(
        "timeline_states",
        vec![
            from("C1", &at(T0, 1), "u2", "A delivered message."),
            deleted,
            pending,
            failed,
        ],
    )
}

/// Offline: a message sent while the connection is down waits as "Queued".
fn timeline_offline() -> Scenario {
    let mut queued = from("C1", &at(T0 + 60, 1), SELF, "Pushing the fix now.");
    queued.state = DeliveryState::Pending;
    queued.client_msg_id = Some(cmid("queued-1"));
    let mut s = general(
        "timeline_offline",
        vec![
            from("C1", &at(T0, 1), "u2", "Is the release branch cut yet?"),
            queued,
        ],
    );
    s.offline = true;
    s.banner = Some(Banner::Offline);
    s
}

/// An expired session: the banner names the workspace and the composer is
/// read-only.
fn composer_session_expired() -> Scenario {
    let mut s = composer("composer_session_expired", None);
    s.expired = true;
    s.banner = Some(Banner::SessionExpired);
    s
}

fn timeline_selected() -> Scenario {
    let picked = at(T0 + 60, 1);
    let mut s = general(
        "timeline_selected",
        vec![
            from("C1", &at(T0, 1), "u2", "Is the release branch cut yet?"),
            from(
                "C1",
                &picked,
                "u3",
                "Yes, cut this morning. Release notes are in the usual doc.",
            ),
            from(
                "C1",
                &at(T0 + 120, 1),
                "u4",
                "Thanks, starting the smoke tests.",
            ),
        ],
    );
    s.selected = Some(ts(&picked));
    s
}

/// The keyboard on the last message, a grouped one-line follow-up above the
/// composer: the Enter hint sits centred on its row.
fn timeline_enter_hint() -> Scenario {
    let picked = at(T0 + 60, 1);
    let mut s = general(
        "timeline_enter_hint",
        vec![
            from("C1", &at(T0, 1), "u2", "Is the release branch cut yet?"),
            from("C1", &at(T0 + 30, 1), "u3", "Yes, cut this morning."),
            from("C1", &picked, "u3", "It is already in the database."),
        ],
    );
    s.selected = Some(ts(&picked));
    s.focus_timeline = true;
    s
}

/// The pointer on a grouped follow-up: its time shows in the avatar gutter.
fn timeline_hover_grouped() -> Scenario {
    let pointed = at(T0 + 120, 1);
    let mut s = general(
        "timeline_hover_grouped",
        vec![
            from("C1", &at(T0, 1), "u2", "Is the release branch cut yet?"),
            from("C1", &at(T0 + 60, 1), "u2", "I can start the notes."),
            from(
                "C1",
                &pointed,
                "u2",
                "Ping me when it is, I will run the smoke tests.",
            ),
        ],
    );
    s.hovered = Some(ts(&pointed));
    s
}

fn reactions() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u2", "Shipped the new onboarding flow.");
    m.reactions = Arc::from([
        reaction("tada", "\u{1F389}", &["u2", "u3", "u4"]),
        reaction("+1", "\u{1F44D}", &[SELF, "u3"]),
        reaction("eyes", "\u{1F440}", &["u4"]),
    ]);
    general("reactions", vec![m])
}

fn thread_open() -> Scenario {
    let root_ts = at(T0, 1);
    let mut root = from("C1", &root_ts, "u2", "Which database should the cache use?");
    root.reply_count = 2;
    root.latest_reply = Some(ts(&at(T0 + 120, 1)));
    root.reply_users = Arc::from([uid("u3"), uid("u4")]);
    let mut r1 = from(
        "C1",
        &at(T0 + 60, 1),
        "u3",
        "SQLite, it is already a dependency.",
    );
    r1.thread_root = Some(ts(&root_ts));
    let mut r2 = from(
        "C1",
        &at(T0 + 120, 1),
        "u4",
        "Agreed, one file and no server.",
    );
    r2.thread_root = Some(ts(&root_ts));
    let mut s = general("thread_open", vec![root, r1, r2]);
    s.thread = Some(ts(&root_ts));
    // The provider can follow threads, so the bell is drawn (board Thread);
    // this one is not followed.
    s.followed = Some(false);
    s
}

/// A thread open beside the channel, whose root carries a wide picture and
/// whose reply carries a plain file: both draw their cards in the panel. The
/// channel column is narrower than the preview box, so the card must not leave
/// a gap under the picture.
fn thread_file_preview() -> Scenario {
    let root_ts = at(T0, 1);
    let mut root = from("C1", &root_ts, "u2", "The header alone.");
    let mut picture = file("F1", "header.png", "image/png", 52_000, FileKind::Image);
    picture.thumbs = Arc::from([domain::Rendition {
        url: domain::RemoteUrl(Arc::from("https://avatars.example.test/page-720x200")),
        width: 720,
        height: 200,
    }]);
    root.files = Arc::from([picture]);
    root.reply_count = 1;
    root.latest_reply = Some(ts(&at(T0 + 60, 1)));
    root.reply_users = Arc::from([uid("u3")]);
    let mut reply = from("C1", &at(T0 + 60, 1), "u3", "Looks right to me.");
    reply.thread_root = Some(ts(&root_ts));
    reply.files = Arc::from([file(
        "F2",
        "export.zip",
        "application/zip",
        48_000,
        FileKind::Other,
    )]);
    let mut s = general("thread_file_preview", vec![root, reply]);
    s.thread = Some(ts(&root_ts));
    s.images_inline = true;
    s
}

/// The same narrow channel column with a plain file and a PDF whose names are
/// longer than it: each name shortens and the download buttons stay inside.
/// The last message has two such files: one row, the next tile peeking in.
fn thread_file_rows() -> Scenario {
    let root_ts = at(T0, 1);
    let mut root = from("C1", &root_ts, "u2", "The export.");
    root.files = Arc::from([file(
        "F1",
        "quarterly-planning-export-final.bin",
        "application/octet-stream",
        12_345,
        FileKind::Other,
    )]);
    root.reply_count = 1;
    root.latest_reply = Some(ts(&at(T0 + 60, 1)));
    root.reply_users = Arc::from([uid("u3")]);
    let mut reply = from("C1", &at(T0 + 60, 1), "u3", "Looks right to me.");
    reply.thread_root = Some(ts(&root_ts));
    // One file a message: two in one would draw as tiles, not name rows.
    let mut pdf = from("C1", &at(T0 + 30, 1), "u4", "And the PDF.");
    pdf.files = Arc::from([file(
        "F2",
        "quarterly-planning-report-final.pdf",
        "application/pdf",
        2_400_000,
        FileKind::Pdf,
    )]);
    let mut two = from("C1", &at(T0 + 90, 1), "u4", "Both again.");
    two.files = Arc::from([
        file(
            "F3",
            "quarterly-planning-export-final.bin",
            "application/octet-stream",
            12_345,
            FileKind::Other,
        ),
        file(
            "F4",
            "quarterly-planning-report-final.pdf",
            "application/pdf",
            2_400_000,
            FileKind::Pdf,
        ),
    ]);
    let mut s = general("thread_file_rows", vec![root, pdf, reply, two]);
    s.thread = Some(ts(&root_ts));
    s
}

/// A channel with two thread replies also sent to it: one whose root is in the
/// window ("Replied to a thread: ...") and one whose root is not loaded.
fn thread_broadcast_channel() -> Scenario {
    let root_ts = at(T0, 1);
    let mut root = from("C1", &root_ts, "u2", "Which database should the cache use?");
    root.reply_count = 1;
    root.latest_reply = Some(ts(&at(T0 + 60, 1)));
    root.reply_users = Arc::from([uid("u3")]);
    let mut loaded = from(
        "C1",
        &at(T0 + 60, 1),
        "u3",
        "SQLite, it is already a dependency.",
    );
    loaded.thread_root = Some(ts(&root_ts));
    loaded.broadcast = true;
    let mut unloaded = from(
        "C1",
        &at(T0 + 120, 1),
        "u4",
        "Release notes are drafted, please review.",
    );
    unloaded.thread_root = Some(ts(&at(T0 - 86_400, 1)));
    unloaded.broadcast = true;
    general("thread_broadcast_channel", vec![root, loaded, unloaded])
}

/// The thread panel with a reply that was also sent to the channel.
fn thread_broadcast_panel() -> Scenario {
    let root_ts = at(T0, 1);
    let mut root = from("C1", &root_ts, "u2", "Which database should the cache use?");
    root.reply_count = 2;
    root.latest_reply = Some(ts(&at(T0 + 120, 1)));
    root.reply_users = Arc::from([uid("u3"), uid("u4")]);
    let mut r1 = from(
        "C1",
        &at(T0 + 60, 1),
        "u3",
        "SQLite, it is already a dependency.",
    );
    r1.thread_root = Some(ts(&root_ts));
    r1.broadcast = true;
    let mut r2 = from(
        "C1",
        &at(T0 + 120, 1),
        "u4",
        "Agreed, one file and no server.",
    );
    r2.thread_root = Some(ts(&root_ts));
    let mut s = general("thread_broadcast_panel", vec![root, r1, r2]);
    s.thread = Some(ts(&root_ts));
    s.followed = Some(false);
    s
}

/// The thread of `thread_open` as the pop-out window shows it.
fn popout_thread() -> Scenario {
    let mut s = thread_open();
    s.name = "popout_thread";
    s
}

/// A search for "cache": two hits on the device, one from the server below
/// them, a note for an ignored filter, and the jump to the first hit shown in
/// the timeline behind it.
fn search_results() -> Scenario {
    let mut msgs: Vec<Message> = (0..7)
        .map(|i| {
            from(
                "C1",
                &at(T0 + i * 60, 1),
                if i % 2 == 0 { "u2" } else { "u3" },
                &format!("Update {i}."),
            )
        })
        .collect();
    msgs[5].text = Arc::from("Which database should the cache use?");
    let mut s = general("search_results", msgs);
    s.jump = Some(ts(&at(T0 + 5 * 60, 1)));
    let hit = |t: &str, conv: &str, who: &str, text: &str| {
        components::SearchRow::message(mid("C1", t), conv, who, "Nov 14, 2023, 22:13", text)
    };
    s.search = Some(SearchStage {
        query: "in:#general cache".into(),
        remote: true,
        results: components::SearchResults {
            query: "in:#general cache".into(),
            rows: vec![
                hit(
                    &at(T0 + 5 * 60, 1),
                    "#general",
                    "Ana Reyes",
                    "Which database should the cache use?",
                ),
                hit(
                    &at(T0 + 2 * 3_600, 1),
                    "#general",
                    "Ben Okafor",
                    "SQLite for the cache.",
                ),
            ],
            remote: vec![hit(
                &at(T0 - DAY, 1),
                "#general",
                "Cy Lindqvist",
                "Cache notes from last week.",
            )],
            warnings: vec!["from:@ghost".into()],
            ..Default::default()
        },
        ..Default::default()
    });
    s
}

/// Several filters as pills before the free text.
fn search_pills() -> Scenario {
    let mut s = search_results();
    s.name = "search_pills";
    if let Some(st) = s.search.as_mut() {
        let query = "in:#general from:@ana has:link after:2023-11-01 -staging cache";
        st.query = query.into();
        st.results.query = query.into();
        st.results.warnings.clear();
        st.results.rows.truncate(1);
        st.results.remote.clear();
    }
    s
}

/// The `before:` select open: the presets and the month calendar.
fn search_date_menu() -> Scenario {
    let mut s = search_results();
    s.name = "search_date_menu";
    s.jump = None;
    if let Some(st) = s.search.as_mut() {
        let query = "before:2023-11-10 cache";
        st.query = query.into();
        st.results.query = query.into();
        st.results.warnings.clear();
        st.results.rows.truncate(1);
        st.results.remote.clear();
        st.filter_menu = Some("before:");
    }
    s
}

/// The field is blank and the user has searched before: the recent searches
/// take the place of the hint, with "Clear".
fn search_recent() -> Scenario {
    let mut s = search_results();
    s.name = "search_recent";
    s.jump = None;
    s.search = Some(SearchStage {
        remote: true,
        recent: vec![
            "in:#general cache".into(),
            "from:@ana deploy".into(),
            "before:2023-11-01 release notes".into(),
        ],
        ..Default::default()
    });
    s
}

/// One local hit selected: the "In context" pane shows it among the held
/// messages around it, with "Jump to message".
fn search_preview() -> Scenario {
    let mut s = search_results();
    s.name = "search_preview";
    if let Some(st) = s.search.as_mut() {
        st.query = "database".into();
        st.results.query = "database".into();
        st.results.rows.truncate(1);
        st.results.remote.clear();
        st.results.warnings.clear();
    }
    s
}

/// The sort menu open over the hits (board Search: Sort, Most relevant ⌄).
fn search_sort_menu() -> Scenario {
    let mut s = search_results();
    s.name = "search_sort_menu";
    if let Some(st) = s.search.as_mut() {
        st.results.warnings.clear();
        // One hit keeps the image within its size budget.
        st.results.rows.truncate(1);
        st.results.remote.clear();
        st.sort_open = true;
    }
    s
}

/// Oldest first while the server has more: the device's and the server's
/// hits mix by time, with no source header, and the panel says only the
/// loaded hits are in order.
fn search_sorted_oldest() -> Scenario {
    let mut s = search_results();
    s.name = "search_sorted_oldest";
    if let Some(st) = s.search.as_mut() {
        st.results.warnings.clear();
        st.results.more = true;
        st.sort = domain::SearchSort::Oldest;
    }
    s
}

/// The search panel with the device offline: local rows and the note.
fn search_offline() -> Scenario {
    let mut s = search_results();
    s.name = "search_offline";
    if let Some(st) = s.search.as_mut() {
        st.results.remote.clear();
        st.results.warnings.clear();
        st.results.offline = true;
    }
    s
}

/// A further page failed to load: the loaded hits stay, the note and
/// "Show more results" sit after them. The server sorts, so the whole button
/// fits without the "Sorted within loaded results" note.
fn search_more_error() -> Scenario {
    let mut s = search_results();
    s.name = "search_more_error";
    if let Some(st) = s.search.as_mut() {
        st.results.warnings.clear();
        st.server_sorts = true;
        // One hit, so the note and the button fit above the fold.
        st.results.rows.truncate(1);
        st.results.remote.clear();
        st.results.more = true;
        st.results.more_error = true;
    }
    s
}

fn composer(name: &'static str, draft: Option<Draft>) -> Scenario {
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "Anything to add before we ship?",
        )],
    );
    s.draft = draft;
    s
}

/// A plugin's pre-send check found a misspelling: the strip above the
/// composer with Fix, Send anyway and Edit (board PluginPanel).
/// The slash menu with two plugins' commands under the built-in: each
/// plugin row's badge names its plugin on the signal soft ground (board
/// ComposerExtras `.src.plug`, "Plugin · notes").
fn composer_slash_plugin() -> Scenario {
    let plug = |name: &str, description: &str, plugin: &str| components::slash_menu::PluginSlash {
        name: name.to_string().into(),
        description: description.to_string().into(),
        plugin: plugin.to_string().into(),
    };
    composer(
        "composer_slash_plugin",
        Some(Draft {
            text: "/re".into(),
            typed: true,
            plugin_slash: vec![
                plug("release", "Draft release notes from merged PRs", "notes"),
                plug(
                    "retro",
                    "Collect what went well and what to change",
                    "standup",
                ),
            ],
            ..Default::default()
        }),
    )
}

/// The slash menu with the workspace's app commands under the built-ins: the
/// Workspace badge and the argument hint beside each name.
fn composer_slash_app() -> Scenario {
    let app = |name: &str, description: &str, usage: &str, app: &str| domain::AppCommand {
        name: name.into(),
        description: description.into(),
        usage: usage.into(),
        app: app.into(),
        key: format!("A-{name}"),
    };
    composer(
        "composer_slash_app",
        Some(Draft {
            text: "/po".into(),
            typed: true,
            app_commands: vec![
                app("poll", "Create a poll", "[question] \"a\" \"b\"", "Polls"),
                app("pomodoro", "Start a focus timer", "[minutes]", "Focus"),
            ],
            ..Default::default()
        }),
    )
}

/// A plugin slash command ran: its note above the composer, labelled with
/// the plugin name, with a line of text and a button.
fn composer_plugin_slash_note() -> Scenario {
    let mut t = TreeBuilder::new(ViewNodeKind::Column);
    t.add(0, vtext("Release notes drafted from 6 merged PRs."));
    t.id(
        0,
        "insert",
        vbutton("Insert in the message", ButtonLook::Default),
    );
    composer(
        "composer_plugin_slash_note",
        Some(Draft {
            text: "Release notes for this week".into(),
            plugin_note: Some(("notes".into(), t.arc())),
            ..Default::default()
        }),
    )
}

/// An app's private reply in the open conversation: the "Only visible to
/// you" label under its text.
fn message_ephemeral_reply() -> Scenario {
    let mut private = from(
        "C1",
        &at(T0, 2),
        "u2",
        "Poll created. Votes are only visible to you until you publish it.",
    );
    private.ephemeral = true;
    general(
        "message_ephemeral_reply",
        vec![
            from("C1", &at(T0, 1), "u1", "/poll lunch? \"pizza\" \"sushi\""),
            private,
        ],
    )
}

fn composer_presend_check() -> Scenario {
    let text = "Tagging tomorow morning instead";
    composer(
        "composer_presend_check",
        Some(Draft {
            text: text.into(),
            presend: vec![components::presend::PresendFinding {
                plugin: "Spellguard".into(),
                range: 8..15,
                message: "\"tomorow\" looks misspelled".into(),
                fix: Some("tomorrow".into()),
            }],
            ..Default::default()
        }),
    )
}

/// The draft is out in the user's editor ("Open in editor"): the banner
/// with Done and Cancel over the read-only draft.
fn composer_open_in_editor() -> Scenario {
    composer(
        "composer_open_in_editor",
        Some(Draft {
            text: "Release notes for *1.4*: faster search and a new theme editor.".into(),
            external_editor: Some("zed"),
            ..Default::default()
        }),
    )
}

/// Someone else typing in the open conversation: the line above the composer.
fn composer_typing() -> Scenario {
    let mut s = composer("composer_typing", None);
    s.typing = vec![uid("u2")];
    s
}

/// The composer with the GIF picker open on a scripted source: two provider
/// tabs and a page of results of mixed shapes (the fixture pictures live on
/// `gifs.example.test`).
fn gif_picker_results() -> Scenario {
    use components::gif_picker::fake::{item, page, ready_tab};
    let mut results = page(
        vec![
            item("cat-wave", "Cat waving", 4, 3),
            item("dog-shrug", "Dog shrugging", 3, 4),
            item("fox-spin", "Fox spinning", 1, 1),
            item("owl-blink", "Owl blinking", 16, 9),
            item("bear-dance", "Bear dancing", 4, 3),
            item("penguin-slide", "Penguin sliding", 4, 3),
            item("otter-float", "Otter floating", 3, 4),
            item("seal-clap", "Seal clapping", 1, 1),
            item("rabbit-hop", "Rabbit hopping", 16, 9),
        ],
        Some("2"),
    );
    if let Some(first) = results.items.first_mut() {
        first.attribution = Some("Powered by Example".into());
    }
    composer(
        "gif_picker_results",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![
                    ready_tab("one", "Example GIFs"),
                    ready_tab("two", "Studio GIFs"),
                ],
                page: results,
            }),
            ..Default::default()
        }),
    )
}

/// The GIF picker while the first results load: the placeholder tiles with
/// the spinner over them.
fn gif_picker_loading() -> Scenario {
    use components::gif_picker::fake::{page, ready_tab};
    let mut s = composer(
        "gif_picker_loading",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: true,
                tabs: vec![
                    ready_tab("one", "Example GIFs"),
                    ready_tab("two", "Studio GIFs"),
                ],
                page: page(Vec::new(), None),
            }),
            ..Default::default()
        }),
    );
    s.spinner_shown = true;
    s
}

/// The GIF picker on a provider that has no API key yet: the set-up card.
fn gif_picker_setup_card() -> Scenario {
    use components::gif_picker::fake::{page, setup_tab};
    composer(
        "gif_picker_setup_card",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![setup_tab("one", "Example GIFs")],
                page: page(Vec::new(), None),
            }),
            ..Default::default()
        }),
    )
}

/// The GIF picker on a plugin the user has not installed yet: the install
/// card (description, hosts, checksum note and Install).
fn gif_picker_install_card() -> Scenario {
    use components::gif_picker::fake::{not_installed_tab, page};
    composer(
        "gif_picker_install_card",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![not_installed_tab("one", "Example GIFs")],
                page: page(Vec::new(), None),
            }),
            ..Default::default()
        }),
    )
}

/// The GIF picker on My GIFs, first in the user's tab order: a pinned
/// listing of the user's folder (no folder is read: the stage answers the
/// local thumbnails with its GIF fixtures) and the "from your folder" footer.
fn gif_picker_my_gifs() -> Scenario {
    use components::gif_picker::fake::{local_item, my_gifs_tab, page, ready_tab};
    let local = |stem: &str, w: u32, h: u32| {
        let mut item = local_item(std::path::Path::new(&format!(
            "/example/Pictures/GIFs/{stem}.gif"
        )));
        (item.width, item.height) = (w, h);
        item
    };
    composer(
        "gif_picker_my_gifs",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![
                    my_gifs_tab("My GIFs"),
                    ready_tab("one", "Example GIFs"),
                    ready_tab("two", "Studio GIFs"),
                ],
                page: page(
                    vec![
                        local("ship-it", 4, 3),
                        local("party-parrot", 1, 1),
                        local("deploy-friday", 16, 9),
                        local("coffee-first", 3, 4),
                        local("rubber-duck", 4, 3),
                        local("lgtm", 1, 1),
                    ],
                    None,
                ),
            }),
            ..Default::default()
        }),
    )
}

/// The GIF picker on My GIFs before a folder is chosen: "Choose a folder".
fn gif_picker_choose_folder() -> Scenario {
    use components::gif_picker::fake::{folder_tab, page, ready_tab};
    composer(
        "gif_picker_choose_folder",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![folder_tab("My GIFs"), ready_tab("one", "Example GIFs")],
                page: page(Vec::new(), None),
            }),
            ..Default::default()
        }),
    )
}

/// The GIF picker with a search that found nothing.
fn gif_picker_empty() -> Scenario {
    use components::gif_picker::fake::{page, ready_tab};
    composer(
        "gif_picker_empty",
        Some(Draft {
            text: "Here comes the reaction ".into(),
            gif_picker: Some(GifPickerOpen {
                loading: false,
                tabs: vec![ready_tab("one", "Example GIFs")],
                page: page(Vec::new(), None),
            }),
            ..Default::default()
        }),
    )
}

/// "composer_empty" shows a public channel the user is not in, opened from
/// search: its messages, and the Join strip in place of the input (the empty
/// input is in every other conversation scenario).
fn composer_join() -> Scenario {
    let p = base();
    let caps = domain::Capabilities {
        channel_admin: true,
        ..domain::ChatProvider::capabilities(&p).clone()
    };
    let p = p.with_capabilities(caps);
    let mut c = conv("C1", "general");
    c.is_member = false;
    p.add_conversation(c);
    p.add_messages(
        &cid("C1"),
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "Anything to add before we ship?",
        )],
    );
    let mut s = scenario("composer_empty", p);
    s.open = Some(cid("C1"));
    s
}

/// A composer with the Send later menu (or its custom fields) open.
fn composer_send_later(name: &'static str, stage: SendLaterStage, server: bool) -> Scenario {
    let mut s = composer(
        name,
        Some(Draft {
            text: "Release notes are ready for review".into(),
            send_later: Some(stage),
            ..Default::default()
        }),
    );
    if server {
        s.scheduled = Some(Scheduled::default());
    }
    s
}

/// The Scheduled view: items of the provider and of Parla, a failed one among them.
fn scheduled_view(name: &'static str, long: bool, edit: Option<&'static str>) -> Scenario {
    let item = |id: &str, text: &str, post_at: u64| domain::ScheduledMessage {
        id: domain::ScheduleId(Arc::from(id)),
        conversation: cid("C1"),
        thread: None,
        text: Arc::from(text),
        post_at: post_at as i64,
    };
    let local = |id: &str, text: &str, post_at: u64, st: domain::LocalScheduleState| {
        domain::LocalSchedule {
            id: domain::ScheduleId(Arc::from(id)),
            conversation: cid("C1"),
            thread: None,
            text: Arc::from(text),
            files: Vec::new(),
            post_at: post_at as i64,
            created_ms: 0,
            state: st,
        }
    };
    let mut s = composer(name, None);
    s.scheduled = Some(Scheduled {
        server: vec![
            item(
                "S1",
                "Standup notes go out first thing",
                NOW_SECS + 10 * 3_600,
            ),
            item("S2", "Reminder: freeze starts Monday", NOW_SECS + 2 * DAY),
        ],
        local: vec![
            local(
                "L1",
                "Design review slides attached",
                NOW_SECS + 10 * 3_600 + 1_800,
                domain::LocalScheduleState::Pending,
            ),
            local(
                "L2",
                "Did this one go out?",
                NOW_SECS - 600,
                domain::LocalScheduleState::Failed("network error".into()),
            ),
        ],
        view: true,
        edit,
        picker: false,
    });
    if long {
        // Pseudo-locale lengths: long texts and tags must wrap inside their cards.
        if let Some(sc) = &mut s.scheduled {
            for m in &mut sc.server {
                m.text = Arc::from(format!("{} {}", m.text, LONG_TEXT));
            }
            for m in &mut sc.local {
                m.text = Arc::from(format!("{} {}", m.text, LONG_TEXT));
            }
            if let Some(m) = sc.local.last_mut() {
                m.state = domain::LocalScheduleState::Failed(
                    "the connection was reset by the peer while sending the message".into(),
                );
            }
        }
    }
    s
}

/// Long text for the pseudo-locale style scenarios.
const LONG_TEXT: &str = "and keep going with a much longer sentence that has to wrap onto several lines without pushing the buttons out of the card";

/// The Drafts view as on the board: channel, direct message, thread and an
/// older channel draft, newest first; `empty` shows the empty state.
fn drafts_view(name: &'static str, empty: bool) -> Scenario {
    use components::{DraftItem, DraftKind};
    let item = |c: &str, thread: Option<&str>, label: &str, kind, text: &str, ago: u64| DraftItem {
        key: domain::DraftKey {
            conversation: cid(c),
            thread: thread.map(|t| MessageTs(Arc::from(t))),
        },
        conversation: label.to_string(),
        kind,
        text: text.to_string(),
        edited: (NOW_SECS - ago) as i64,
    };
    let items = if empty {
        Vec::new()
    } else {
        vec![
            item(
                "C1",
                None,
                "#general",
                DraftKind::Channel,
                "Proposal for accent presets: keep five, drop the free picker until the contrast check lands",
                300,
            ),
            item(
                "D1",
                None,
                "Ana Reyes",
                DraftKind::Direct,
                "Can you check the dark baselines before Friday?",
                3_600,
            ),
            item(
                "C2",
                Some("1700000000.000100"),
                "#design",
                DraftKind::Thread,
                "I think the flake is the store test under load, not the theme change.",
                DAY,
            ),
            item(
                "C3",
                None,
                "#random",
                DraftKind::Channel,
                "Draft announcement for the site launch",
                3 * DAY,
            ),
        ]
    };
    let mut s = composer(name, None);
    s.saved_drafts = Some(Drafts { items, view: true });
    s
}

/// The sidebar with Channels and Direct messages collapsed: only the unread
/// rows and the open one stay, under a closed chevron.
fn sidebar_sections_collapsed() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "sidebar_sections_collapsed";
    s.collapsed = vec![
        components::SidebarSection::Channels,
        components::SidebarSection::DirectMessages,
    ];
    s
}

fn custom_section(id: u32, name: &str, convs: &[&str]) -> settings::CustomSection {
    settings::CustomSection {
        id,
        name: name.into(),
        conversations: convs.iter().map(|c| c.to_string()).collect(),
        remote: None,
        dirty: false,
        edit_gen: 0,
    }
}

/// The user's own sections above Channels: "Focus" holds two channels and a
/// direct message, "Clients" the private channel, "Launch" is still empty.
fn sidebar_custom_sections() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "sidebar_custom_sections";
    s.sidebar_sections = vec![
        custom_section(1, "Focus", &["C2", "C4", "D1"]),
        custom_section(2, "Clients", &["C5"]),
        custom_section(3, "Launch", &[]),
    ];
    s
}

/// Organise mode: handles on every row, the section "..." buttons, Done, and
/// the "New section" field under the list.
fn sidebar_organise() -> Scenario {
    let mut s = sidebar_custom_sections();
    s.name = "sidebar_organise";
    s.sidebar_organise = true;
    s
}

/// Organise mode with a short list: the "New section" field follows the
/// last section instead of sitting at the foot (board SidebarOrganise).
fn sidebar_organise_short() -> Scenario {
    let mut s = general("sidebar_organise_short", Vec::new());
    s.sidebar_sections = vec![custom_section(1, "Launch", &[])];
    s.sidebar_organise = true;
    s
}

/// A custom section's menu: Rename, Move up, Move down, Delete section.
fn sidebar_section_menu() -> Scenario {
    let mut s = sidebar_custom_sections();
    s.name = "sidebar_section_menu";
    s.section_menu = Some(2);
    s
}

/// The sidebar settings popover from the sidebar header.
fn sidebar_settings_popover() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "sidebar_settings_popover";
    s.sidebar_settings = true;
    s
}

/// The Reminders view for a provider that keeps none: upcoming, recurring and
/// completed reminders, with the local note. The overdue one is about a message.
fn reminders_view(name: &'static str, empty: bool) -> Scenario {
    reminders_stage(name, empty, None, None)
}

fn reminders_stage(
    name: &'static str,
    empty: bool,
    edit: Option<&'static str>,
    snooze: Option<&'static str>,
) -> Scenario {
    let item = |id: &str, text: &str, due: Option<u64>, recurring: bool, completed: bool| {
        domain::Reminder {
            id: domain::ReminderId(Arc::from(id)),
            text: Arc::from(text),
            due: due.map(|d| d as i64),
            recurring,
            completed,
            fired: false,
            interval_secs: if recurring { 7 * DAY as i64 } else { 0 },
            for_user: uid("u1"),
            link: (id == "R0").then(|| {
                domain::ReminderLink::new(
                    domain::MessageId {
                        conversation: cid("C1"),
                        ts: ts(&at(T0, 1)),
                    },
                    Some(uid("u2")),
                    "Can you sanity check the contrast on the dark sidebar?",
                )
            }),
            snoozed_until: None,
        }
    };
    let items = Some(if empty {
        Vec::new()
    } else {
        vec![
            item(
                "R0",
                "Reply about the sidebar contrast",
                Some(NOW_SECS - 7_200),
                false,
                false,
            ),
            item(
                "R1",
                "Send the release notes",
                Some(NOW_SECS + 3_600),
                false,
                false,
            ),
            item(
                "R2",
                "Call the vendor back",
                Some(NOW_SECS + DAY + 5_400),
                false,
                false,
            ),
            item("R3", "Water the plants", None, false, false),
            item(
                "R4",
                "Weekly planning",
                Some(NOW_SECS + 2 * DAY),
                true,
                false,
            ),
            item("R5", "Book the venue", Some(NOW_SECS - DAY), false, true),
        ]
    });
    let mut s = composer(name, None);
    s.reminders = Some(Reminders {
        items,
        local: true,
        view: true,
        edit,
        snooze,
    });
    s
}

/// `thread_open` where the provider can follow threads and this one is followed.
fn thread_followed() -> Scenario {
    let mut s = thread_open();
    s.name = "thread_followed";
    s.followed = Some(true);
    s
}

fn profile_of(user: &str, name: &str) -> domain::Profile {
    domain::Profile {
        user: uid(user),
        display_name: Arc::from(name),
        own_display_name: Default::default(),
        real_name: Arc::from(name),
        title: None,
        pronouns: None,
        tz: None,
        status: None,
        email: None,
        phone: None,
        fields: Vec::new(),
        image: None,
        is_bot: false,
        deleted: false,
    }
}

/// The channel details panel beside a channel with a topic and people: the
/// header's star, stack, LiveCall and details buttons show, and the panel is on
/// `tab`.
/// `recent`: the provider lists no members, so the panel falls back to the
/// people who wrote in the loaded window.
fn channel_details(name: &'static str, tab: components::DetailsTab, recent: bool) -> Scenario {
    channel_details_with(name, tab, recent, false)
}

/// [`channel_details`]; `admin`: the provider has channel admin, so About
/// shows Edit and Add people.
fn channel_details_with(
    name: &'static str,
    tab: components::DetailsTab,
    recent: bool,
    admin: bool,
) -> Scenario {
    channel_details_caps(
        name,
        tab,
        recent,
        domain::Capabilities {
            channel_admin: admin,
            ..Default::default()
        },
    )
}

/// [`channel_details`] with the provider's capabilities.
fn channel_details_caps(
    name: &'static str,
    tab: components::DetailsTab,
    recent: bool,
    caps: domain::Capabilities,
) -> Scenario {
    let p = if caps == domain::Capabilities::default() {
        base()
    } else {
        base().with_capabilities(caps)
    };
    let mut c = conv("C1", "design-system");
    c.topic = Arc::from("Tokens, components and the theme format.");
    c.member_count = Some(42);
    if !recent {
        c.member_ids = Arc::from([uid("u1"), uid("u2"), uid("u3"), uid("u4"), uid("u5")]);
    }
    p.add_conversation(c);
    for (id, who) in [
        ("u2", "Aiko Tanaka"),
        ("u3", "Jonas Weber"),
        ("u4", "Priya Raman"),
        ("u5", "Lena Fischer"),
    ] {
        p.add_member(member(id, who));
    }
    p.add_messages(
        &cid("C1"),
        vec![
            from(
                "C1",
                &at(T0, 1),
                "u4",
                "Personal overrides stay tiny: one object in your theme file.",
            ),
            from(
                "C1",
                &at(T0 + 60, 1),
                "u3",
                "Added Sam and Lena to the channel for the review.",
            ),
        ],
    );
    let mut s = scenario(name, p);
    s.open = Some(cid("C1"));
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s.presence = vec![(uid("u2"), true), (uid("u3"), true), (uid("u4"), false)];
    s.details = Some(tab);
    s
}

/// The members tab with a person's options menu open: Message and View
/// profile (the provider can open a direct message).
fn channel_details_member_menu() -> Scenario {
    let mut s = channel_details_caps(
        "channel_details_member_menu",
        components::DetailsTab::Members,
        false,
        domain::Capabilities {
            open_direct: true,
            ..Default::default()
        },
    );
    s.details_member_menu = Some(uid("u3"));
    s
}

/// The same menu where the provider can remove members: Remove from channel
/// follows View profile, in the error colour.
fn channel_details_member_menu_remove() -> Scenario {
    let mut s = channel_details_caps(
        "channel_details_member_menu_remove",
        components::DetailsTab::Members,
        false,
        domain::Capabilities {
            open_direct: true,
            remove_member: true,
            ..Default::default()
        },
    );
    s.details_member_menu = Some(uid("u3"));
    s
}

/// Members with profile pictures in the channel details list (presence dots
/// on their corners) beside a message list with the same pictures. The test
/// pictures have dark blue corners (`edge-*` in the stage's fetcher), so a
/// square photo showing outside its rounded edge stands out.
fn profile_pictures() -> Scenario {
    let s = channel_details("profile_pictures", components::DetailsTab::Members, false);
    for (id, who, pic) in [
        ("u2", "Aiko Tanaka", "edge-aiko"),
        ("u3", "Jonas Weber", "edge-jonas"),
        ("u4", "Priya Raman", "edge-priya"),
        ("u5", "Lena Fischer", "edge-wide-lena"),
    ] {
        let mut m = member(id, who);
        let url = ImageRef::Web(Arc::from(format!("https://avatars.example.test/{pic}.png")));
        m.avatar = domain::Avatar::new(Some(url.clone()), Some(url));
        s.provider.add_member(m);
    }
    s
}

/// [`people_directory`] with profile pictures on the cards (large avatars with
/// presence dots).
fn people_directory_pictures() -> Scenario {
    let s = people_directory("people_directory_pictures", "");
    for (id, n, pic) in [
        ("u2", "Aiko Tanaka", "edge-aiko"),
        ("u3", "Jonas Weber", "edge-jonas"),
        ("u4", "Priya Raman", "edge-wide-priya"),
        ("u5", "Sam Okafor", "edge-sam"),
    ] {
        let mut m = member(id, n);
        let url = ImageRef::Web(Arc::from(format!("https://avatars.example.test/{pic}.png")));
        m.avatar = domain::Avatar::new(Some(url.clone()), Some(url));
        s.provider.add_member(m);
    }
    s
}

/// The People directory beside `#general`, as on the DirectMessages board:
/// designers with titles, local times and presence, a person without either
/// and a bot (hidden by the default filters). `query` is typed in the field.
fn people_directory(name: &'static str, query: &'static str) -> Scenario {
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "The new cards are in the canvas.",
        )],
    );
    let people = [
        (
            "u2",
            "Aiko Tanaka",
            Some("Product designer"),
            Some("Asia/Tokyo"),
            Some(false),
        ),
        (
            "u3",
            "Jonas Weber",
            Some("Design engineer"),
            Some("Europe/Berlin"),
            Some(true),
        ),
        (
            "u4",
            "Priya Raman",
            Some("Design lead"),
            Some("Asia/Kolkata"),
            Some(true),
        ),
        (
            "u5",
            "Sam Okafor",
            Some("Brand designer"),
            Some("Africa/Lagos"),
            Some(false),
        ),
        (
            "u6",
            "Lena Novak",
            Some("UX researcher"),
            Some("Europe/Prague"),
            None,
        ),
        (
            "u7",
            "Tomás Silva",
            Some("Motion designer"),
            Some("Europe/Lisbon"),
            Some(false),
        ),
        ("u8", "Noor Haddad", None, None, None),
    ];
    for (id, n, title, tz, active) in people {
        let mut m = member(id, n);
        m.title = title.map(Arc::from);
        m.tz = tz.map(Arc::from);
        // Jonas has a status: the card shows its emoji after the name.
        if id == "u3" {
            m.status = Some(domain::Status {
                emoji: Some(emoji("headphones", "\u{1f3a7}")),
                text: Arc::from("Focusing"),
                expires: None,
            });
        }
        s.provider.add_member(m);
        if let Some(a) = active {
            s.presence.push((uid(id), a));
        }
    }
    let mut bot = member("b1", "Deploy Bot");
    bot.is_bot = true;
    s.provider.add_member(bot);
    s.people = Some(PeopleStage { query });
    s
}

/// Adds the groups of the group scenarios: "Design crew" with a description
/// and "Desktop app" without one (its description row is hidden).
fn add_design_groups(s: &Scenario) {
    for (id, handle, name, desc, mine, members) in [
        (
            "S1",
            "design",
            "Design crew",
            "Everyone who makes the product look right.",
            true,
            &["u1", "u2", "u3", "u4", "u5", "u6"][..],
        ),
        ("S2", "desktop", "Desktop app", "", false, &["u3", "u7"][..]),
    ] {
        s.provider.add_user_group(domain::UserGroup {
            id: id.into(),
            handle: handle.into(),
            name: name.into(),
            member_count: members.len() as u32,
            is_member: mine,
            description: desc.into(),
        });
        s.provider
            .add_user_group_members(id, members.iter().map(|u| uid(u)).collect());
    }
}

/// People search for "des": the groups whose handle or name matches show in a
/// "Groups" section above the people.
fn people_directory_groups() -> Scenario {
    let s = people_directory("people_directory_groups", "des");
    add_design_groups(&s);
    s
}

/// The group panel beside the conversation: handle, name, description, the
/// member count and the members (or the spinner while they load).
fn group_panel(name: &'static str, loading: bool) -> Scenario {
    let mut s = people_directory(name, "");
    s.people = None;
    add_design_groups(&s);
    s.group = Some(GroupStage { id: "S1", loading });
    s
}

/// Ana Reyes' profile beside the conversation: status, local time, pause,
/// live_call, contact details and custom fields, with a "Message" button.
fn profile_panel() -> Scenario {
    let mut s = general(
        "profile_panel",
        vec![
            from("C1", &at(T0, 1), "u2", "Morning, the cache layout is in."),
            from("C1", &at(T0 + 60, 1), "u3", "Thanks, looking now."),
        ],
    );
    s.provider.add_member({
        let mut m = member("u2", "Ana Reyes");
        m.status = Some(domain::Status {
            emoji: Some(emoji("thumbsup", "\u{1f44d}")),
            text: Arc::from("Reviewing"),
            expires: None,
        });
        m
    });
    let mut dm = conv("D1", "Ana Reyes");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    s.provider.add_conversation(dm);
    let mut p = profile_of("u2", "Ana Reyes");
    p.real_name = Arc::from("Ana Reyes Soto");
    p.pronouns = Some(Arc::from("she/her"));
    p.title = Some(Arc::from("Staff engineer"));
    p.tz = Some(Arc::from("Asia/Kolkata"));
    p.status = Some(domain::Status {
        emoji: Some(emoji("thumbsup", "\u{1f44d}")),
        text: Arc::from("Reviewing"),
        expires: None,
    });
    p.email = Some(Arc::from("ana@example.com"));
    p.phone = Some(Arc::from("+34 600 000 000"));
    p.fields = vec![
        domain::ProfileField {
            id: Arc::from("Xf_team"),
            label: Arc::from("Team"),
            value: Arc::from("Platform"),
        },
        domain::ProfileField {
            id: Arc::from("Xf_office"),
            label: Arc::from("Office"),
            value: Arc::from("Barcelona"),
        },
    ];
    s.profile = Some(ProfileStage {
        profile: p,
        dm: true,
        dnd_secs: Some(1_800),
        live_call: true,
        presence_setting: None,
        dialog: false,
        dialog_custom: false,
        dialog_preset: None,
        failed: false,
        picture_view: None,
        picture_menu: false,
        edit: false,
        editor: false,
    });
    s
}

/// The profile with a picture: it fills the whole cover, from a wide source.
fn profile_panel_photo_wide() -> Scenario {
    profile_panel_photo("profile_panel_photo_wide", "edge-wide-ana")
}

/// The profile with a picture: it fills the whole cover, from a tall source.
fn profile_panel_photo_tall() -> Scenario {
    profile_panel_photo("profile_panel_photo_tall", "tall-ana")
}

/// The wide picture shown whole inside the cover.
fn profile_panel_photo_wide_fit() -> Scenario {
    profile_panel_photo_view(
        "profile_panel_photo_wide_fit",
        "edge-wide-ana",
        components::PictureView::Fit,
        false,
    )
}

/// The tall picture shown whole inside the cover.
fn profile_panel_photo_tall_fit() -> Scenario {
    profile_panel_photo_view(
        "profile_panel_photo_tall_fit",
        "tall-ana",
        components::PictureView::Fit,
        false,
    )
}

/// The wide picture at its actual size, centred and clipped by the cover.
fn profile_panel_photo_wide_actual() -> Scenario {
    profile_panel_photo_view(
        "profile_panel_photo_wide_actual",
        "edge-wide-ana",
        components::PictureView::Actual,
        false,
    )
}

/// The tall picture at its actual size, centred and clipped by the cover.
fn profile_panel_photo_tall_actual() -> Scenario {
    profile_panel_photo_view(
        "profile_panel_photo_tall_actual",
        "tall-ana",
        components::PictureView::Actual,
        false,
    )
}

/// The picture view menu open over the cover (Fit chosen, ticked).
fn profile_panel_photo_menu() -> Scenario {
    profile_panel_photo_view(
        "profile_panel_photo_menu",
        "edge-wide-ana",
        components::PictureView::Fit,
        true,
    )
}

fn profile_panel_photo_view(
    name: &'static str,
    picture: &str,
    view: components::PictureView,
    menu: bool,
) -> Scenario {
    let mut s = profile_panel_photo(name, picture);
    if let Some(p) = s.profile.as_mut() {
        p.picture_view = Some(view);
        p.picture_menu = menu;
    }
    s
}

fn profile_panel_photo(name: &'static str, picture: &str) -> Scenario {
    let mut s = profile_panel();
    s.name = name;
    if let Some(p) = s.profile.as_mut() {
        p.profile.image = Some(ImageRef::Web(
            format!("https://avatars.example.test/{picture}.png").into(),
        ));
    }
    s
}

/// The profile failed to load and nothing is cached: the error and Retry.
fn profile_load_error() -> Scenario {
    let mut s = profile_panel();
    s.name = "profile_load_error";
    if let Some(p) = s.profile.as_mut() {
        p.failed = true;
    }
    s
}

/// The general channel with a channel admin dialog open over it.
fn channel_admin(name: &'static str, stage: AdminStage) -> Scenario {
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "Morning, the cache layout is in.",
        )],
    );
    s.admin = Some(stage);
    s
}

fn browse_stage() -> AdminStage {
    AdminStage::Browse(browse_rows())
}

fn browse_rows() -> Vec<components::BrowseRow> {
    let row =
        |id: &str, name: &str, private, purpose: &str, members, is_member| components::BrowseRow {
            id: ConversationId(Arc::from(id)),
            name: name.to_string().into(),
            private,
            purpose: purpose.to_string().into(),
            members: Some(members),
            is_member,
            archived: false,
        };
    vec![
        row(
            "C20",
            "design-crit",
            false,
            "Show work early, get feedback on Fridays",
            14,
            false,
        ),
        row(
            "C1",
            "general",
            false,
            "Company wide news and announcements",
            42,
            true,
        ),
        row("C21", "launch-plan", true, "", 5, true),
        row(
            "C22",
            "random",
            false,
            "Anything that does not fit elsewhere",
            38,
            false,
        ),
    ]
}

/// Not joined, most members first, with more pages to load: the chips, the
/// sort and the note that both apply to the loaded pages.
fn browse_filtered_stage() -> AdminStage {
    AdminStage::BrowseFiltered(
        browse_rows(),
        components::BrowseFilter::NotJoined,
        components::BrowseSort::Members,
    )
}

/// The Archived chip on, two archived channels: the muted mark and Unarchive.
fn browse_archived_stage() -> AdminStage {
    let row = |id: &str, name: &str, purpose: &str, members| components::BrowseRow {
        id: ConversationId(Arc::from(id)),
        name: name.to_string().into(),
        private: false,
        purpose: purpose.to_string().into(),
        members: Some(members),
        is_member: false,
        archived: true,
    };
    AdminStage::BrowseArchived(vec![
        row(
            "C30",
            "launch-2025",
            "The 2025 launch, kept for reference",
            31,
        ),
        row("C31", "q3-retro", "", 12),
    ])
}

fn invite_stage() -> AdminStage {
    let row = |id: &str, name: &str, handle: &str| components::InviteRow {
        id: domain::UserId(Arc::from(id)),
        name: name.to_string().into(),
        detail: handle.to_string().into(),
    };
    AdminStage::Invite {
        title: "Add people to #general",
        people: vec![
            row("u4", "Aiko Tanaka", "@aiko"),
            row("u5", "Bruno Costa", "@bruno"),
            row("u6", "Chen Wei", ""),
        ],
        picked: vec![1],
        note: None,
        submit: None,
    }
}

/// The row menu's "Add people...": a note says what it does.
fn group_add_stage() -> AdminStage {
    let AdminStage::Invite { people, .. } = invite_stage() else {
        unreachable!("invite_stage is an invite")
    };
    AdminStage::Invite {
        title: "Add people to this conversation",
        people,
        picked: vec![1],
        note: Some("This starts a new group message. Earlier messages stay here."),
        submit: Some("Start"),
    }
}

/// New message, "Message several people": the same picker, started from
/// the New message action.
fn new_message_stage() -> AdminStage {
    let AdminStage::Invite { people, .. } = invite_stage() else {
        unreachable!("invite_stage is an invite")
    };
    AdminStage::Invite {
        title: "New message",
        people,
        picked: vec![0, 2],
        note: None,
        submit: Some("Start"),
    }
}

/// The own profile with the status dialog open over the window.
fn status_dialog(name: &'static str, custom: bool) -> Scenario {
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "Morning, the cache layout is in.",
        )],
    );
    let mut p = profile_of(SELF, "Me");
    p.title = Some(Arc::from("Engineer"));
    p.tz = Some(Arc::from("Europe/Madrid"));
    s.profile = Some(ProfileStage {
        profile: p,
        dm: false,
        dnd_secs: None,
        live_call: false,
        presence_setting: Some(domain::PresenceSetting::Auto),
        dialog: true,
        dialog_custom: custom,
        dialog_preset: None,
        failed: false,
        picture_view: None,
        picture_menu: false,
        edit: false,
        editor: false,
    });
    s
}

/// The own profile with the editor open over the window: names, title,
/// pronouns and the workspace's Team and Office fields.
fn profile_editor() -> Scenario {
    let mut s = status_dialog("profile_editor", false);
    let mut p = profile_of(SELF, "Me");
    p.real_name = Arc::from("Maya Lindqvist");
    p.title = Some(Arc::from("Engineer"));
    p.pronouns = Some(Arc::from("she/her"));
    p.tz = Some(Arc::from("Europe/Madrid"));
    p.fields = vec![domain::ProfileField {
        id: Arc::from("Xf_team"),
        label: Arc::from("Team"),
        value: Arc::from("Platform"),
    }];
    if let Some(st) = s.profile.as_mut() {
        st.profile = p;
        st.dialog = false;
        st.edit = true;
        st.editor = true;
    }
    s
}

/// The own profile with a photo and the picture menu open: Upload and the
/// destructive "Remove photo" row (error colour on the menu ground).
fn profile_panel_own_photo_menu() -> Scenario {
    let mut s = status_dialog("profile_panel_own_photo_menu", false);
    if let Some(st) = s.profile.as_mut() {
        st.profile.image = Some(ImageRef::Web(
            "https://avatars.example.test/edge-wide-ana.png".into(),
        ));
        st.dialog = false;
        st.edit = true;
        st.picture_menu = true;
    }
    s
}

/// The status dialog with the "Focusing" preset picked.
fn status_presets() -> Scenario {
    let mut s = status_dialog("status_presets", false);
    if let Some(p) = s.profile.as_mut() {
        p.dialog_preset = Some(0);
    }
    s
}

/// A direct message with Aiko: avatar with presence, away, her local time
/// (Tokyo) and status in the header, LiveCall and View profile.
fn dm_scenario(name: &'static str, messages: bool) -> Scenario {
    let p = base();
    p.add_member({
        let mut m = member("u5", "Aiko Tanaka");
        // A profile picture: the header, the intro and the message row show it
        // in place of the initials ("Me" has none and keeps them).
        let pic = ImageRef::Web(Arc::from("https://avatars.example.test/aiko.png"));
        m.avatar = domain::Avatar::new(Some(pic.clone()), Some(pic));
        m.status = Some(domain::Status {
            emoji: Some(emoji("headphones", "\u{1f3a7}")),
            text: Arc::from("Reviewing baselines until Friday"),
            expires: None,
        });
        m
    });
    let mut dm = conv("D5", "Aiko Tanaka");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u5"));
    p.add_conversation(dm);
    if messages {
        p.add_messages(
            &cid("D5"),
            vec![
                from("D5", &at(T0, 1), "u5", "Morning! The new baselines are up."),
                from("D5", &at(T0 + 60, 1), SELF, "Great, looking now."),
            ],
        );
    }
    let mut s = scenario(name, p);
    s.open = Some(cid("D5"));
    s.presence = vec![(uid("u5"), false)];
    let mut prof = profile_of("u5", "Aiko Tanaka");
    prof.tz = Some(Arc::from("Asia/Tokyo"));
    s.profiles = vec![prof];
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// A group conversation with nothing in it yet: the intro stacks the others'
/// avatars and says how many people it holds (board DirectMessages).
fn dm_group_intro() -> Scenario {
    let mut s = dm_scenario("dm_group_intro", false);
    for (id, name) in [("u6", "Lena Fischer"), ("u7", "Tom\u{e1}s Ruiz")] {
        s.provider.add_member(member(id, name));
    }
    let mut g = conv("G7", "Aiko, Lena, Tom\u{e1}s");
    g.kind = ConversationKind::Group;
    g.member_ids = Arc::from([uid(SELF), uid("u5"), uid("u6"), uid("u7")]);
    s.provider.add_conversation(g);
    s.open = Some(cid("G7"));
    s
}

/// The rail ends with Settings and the signed-in user's avatar (active).
fn rail_self() -> Scenario {
    let mut s = rail_and_header();
    s.name = "rail_self";
    s.presence = vec![(uid(SELF), true)];
    if let Some(c) = s.chrome.as_mut() {
        c.me = true;
    }
    s
}

/// Nine workspaces, the sixth selected, with Settings and the avatar: the list
/// scrolls between the top entries and the pinned add tile, gear and avatar.
fn rail_scroll() -> Scenario {
    let mut s = rail_and_header();
    s.name = "rail_scroll";
    s.presence = vec![(uid(SELF), true)];
    let items: Vec<_> = (0..9)
        .map(|i| {
            rail_ws(
                &format!("w{i}"),
                &format!("Workspace {}", i + 1),
                0,
                false,
                i == 5,
            )
        })
        .map(components::rail::RailItem::Workspace)
        .collect();
    if let Some(c) = s.chrome.as_mut() {
        c.me = true;
        c.rail = Some(items.into());
    }
    s
}

/// Pins, bookmarks, Later and Threads for a provider that has them: `show`
/// picks what is open, `menu` opens the actions menu on the reader's message.
fn collections(name: &'static str, show: CollectionsShow, menu: bool) -> Scenario {
    let mut msgs = vec![
        from("C1", &at(T0, 1), "u2", "Release candidate is tagged."),
        from(
            "C1",
            &at(T0 + 60, 1),
            "u3",
            "The migration runs in under a minute on the sample data.",
        ),
        from("C1", &at(T0 + 120, 1), "u4", "Thanks, merging after lunch."),
    ];
    // The actions menu offers edit and delete on the reader's own messages:
    // the fixture opens it on one so every row of the menu is drawn.
    if menu {
        msgs.push(from(
            "C1",
            &at(T0 + 180, 1),
            SELF,
            "Saving the release notes here.",
        ));
    }
    let menu_at = at(T0 + 180, 1);
    let mut s = general(name, msgs.clone());
    s.provider.add_conversation(conv("C2", "design"));
    let mut design = from("C2", &at(T0 + 300, 1), "u2", "Spacing tokens are final.");
    design.reply_count = 4;
    let mut older = from(
        "C1",
        &at(T0 - DAY, 1),
        "u4",
        "Rollout checklist: backups, flags, comms.",
    );
    older.reply_count = 2;
    let link = |id: &str, title: &str, url: &str| domain::Bookmark {
        id: domain::BookmarkId(Arc::from(id)),
        conversation: cid("C1"),
        title: Arc::from(title),
        link: Arc::from(url),
        emoji: None,
    };
    s.collections = Some(Collections {
        pins: Some(vec![
            domain::Pin {
                message: msgs[1].id.clone(),
                by: Some(uid("u2")),
                at: (T0 + 600) as i64,
            },
            domain::Pin {
                message: older.id.clone(),
                by: Some(uid(SELF)),
                at: (T0 + 300) as i64,
            },
        ]),
        bookmarks: Some(vec![
            link("B1", "Runbook", "https://example.com/runbook"),
            link("B2", "Dashboard", "https://example.com/dash"),
            link("B3", "Oncall", "mailto:oncall@example.com"),
        ]),
        saved: Some(domain::Page {
            items: vec![
                domain::SavedItem {
                    message: msgs[0].id.clone(),
                    saved_at: (T0 + 30) as i64,
                    due: Some((T0 + 3 * DAY) as i64),
                    done: false,
                    archived: false,
                },
                domain::SavedItem {
                    message: design.id.clone(),
                    saved_at: (T0 + 400) as i64,
                    // Due earlier today: the board's "Overdue · 09:00" pill.
                    due: Some((NOW_SECS - 2 * 3_600) as i64),
                    done: false,
                    archived: false,
                },
                domain::SavedItem {
                    message: older.id.clone(),
                    saved_at: (T0 - 3_600) as i64,
                    due: None,
                    done: true,
                    archived: false,
                },
            ],
            next: Some(Arc::from("more")),
        }),
        inbox: Some(domain::Page {
            items: vec![
                domain::InboxThread {
                    root: design.id.clone(),
                    unread_replies: 3,
                    mentions: 1,
                    latest: ts(&at(T0 + 900, 1)),
                },
                domain::InboxThread {
                    root: older.id.clone(),
                    unread_replies: 0,
                    mentions: 0,
                    latest: ts(&at(T0 - 60, 1)),
                },
            ],
            next: None,
        }),
        held: vec![design, older],
        show,
        editing_bookmark: (name == "bookmarks_bar_editing")
            .then(|| domain::BookmarkId(Arc::from("B2"))),
        menu: menu.then(|| ts(&menu_at)),
        ..Default::default()
    });
    if show == CollectionsShow::Pins || name.starts_with("bookmarks_bar") {
        s.chrome = Some(Chrome {
            me: false,
            icon: None,
            rail: None,
        });
    }
    s
}

/// The Later view on a provider that manages saved items: the tabs over the
/// list and the row actions. In progress holds a due and an overdue item;
/// Completed holds done ones.
fn later_tab(name: &'static str, filter: domain::SavedFilter) -> Scenario {
    let mut s = collections(name, CollectionsShow::Later, false);
    let c = s.collections.as_mut().expect("collections");
    c.saved_manage = true;
    c.saved_archive = true;
    c.saved_filter = filter;
    if let Some(page) = c.saved.as_mut() {
        page.items.retain(|i| filter.admits(i));
        if filter == domain::SavedFilter::Completed {
            let mut more = page.items[0].clone();
            more.due = Some((NOW_SECS - 3 * DAY) as i64);
            more.saved_at -= 7_200;
            more.message = c.held[0].id.clone();
            page.items.push(more);
        }
        page.next = None;
    }
    s
}

/// A drafted message whose custom emoji is an atomic span, drawn as its image.
fn composer_custom_emoji() -> Scenario {
    let text = "Shipped it :partyparrot: nice";
    let mut s = composer(
        "composer_custom_emoji",
        Some(Draft {
            text: text.into(),
            spans: vec![domain::ComposedSpan {
                range: 11..24,
                inline: Inline::Emoji(EmojiRef {
                    shortcode: "partyparrot".into(),
                    unicode: None,
                    skin_tone: None,
                }),
            }],
            select: Some(text.len()..text.len()),
            ..Default::default()
        }),
    );
    s.custom_emoji_capability = true;
    s.provider.add_custom_emoji(CustomEmoji {
        shortcode: "partyparrot".into(),
        image: ImageRef::Web("https://example.invalid/emoji/partyparrot.png".into()),
    });
    s
}

/// A composer holding live-styled text: bold, italic, underline, strike, inline code, a
/// quote, a code block and a mention pill, none of the markers visible.
fn composer_live_formatting() -> Scenario {
    let text = "*bold* _italic_ underline ~strike~ `code` @Aiko Tanaka\n> a quote\n```\nlet shipped = true;\n```";
    let at_mention = text.find("@Aiko Tanaka").unwrap();
    composer(
        "composer_live_formatting",
        Some(Draft {
            text: text.into(),
            spans: vec![domain::ComposedSpan {
                range: at_mention..at_mention + "@Aiko Tanaka".len(),
                inline: Inline::User {
                    id: uid("u2"),
                    label: Some(Arc::from("Aiko Tanaka")),
                },
            }],
            markup: true,
            // In "bold italic underline strike code": the word "underline".
            underline: Some(12..21),
            ..Default::default()
        }),
    )
}

/// A draft with two code blocks, each with its own language label.
fn composer_code_blocks() -> Scenario {
    let text = "Both ends:\n```javascript\nconst shipped = true;\n```\nand\n```python\nshipped = True\n```";
    composer(
        "composer_code_blocks",
        Some(Draft {
            text: text.into(),
            markup: true,
            ..Default::default()
        }),
    )
}

/// The language list of a code block, filtered by what was typed.
fn composer_code_language_search() -> Scenario {
    composer(
        "composer_code_language_search",
        Some(Draft {
            text: "```javascript\nconst shipped = true;\n```".into(),
            markup: true,
            code_language_search: Some("java"),
            ..Default::default()
        }),
    )
}

/// A draft taller than the composer, scrolled to its caret with the scrollbar.
fn composer_scrolled() -> Scenario {
    let text = (1..=24)
        .map(|n| format!("Release checklist, step {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    composer(
        "composer_scrolled",
        Some(Draft {
            text,
            ..Default::default()
        }),
    )
}

/// The composer's emoji button picker on the Custom tab, over many custom emoji.
fn emoji_picker_custom() -> Scenario {
    let mut s = composer(
        "emoji_picker_custom",
        Some(Draft {
            text: "Shipping on Friday ".into(),
            emoji_picker: true,
            emoji_picker_custom: true,
            ..Default::default()
        }),
    );
    s.custom_emoji_capability = true;
    for (i, code) in [
        "partyparrot",
        "partyparty",
        "shipit",
        "taco",
        "tada",
        "thumbsup",
        "rocket",
        "sparkles",
        "fire",
        "eyes",
        "wave",
        "heart",
        "coffee",
        "pizza",
        "cat",
        "dog",
        "sun",
        "moon",
        "star",
        "penguin",
    ]
    .into_iter()
    .enumerate()
    {
        s.provider.add_custom_emoji(CustomEmoji {
            shortcode: code.into(),
            image: ImageRef::Web(format!("https://example.invalid/emoji/{i}.png").into()),
        });
    }
    s
}

/// A composer with a picker open on `text`, over a workspace with a few channels.
fn composer_picker(name: &'static str, text: &str) -> Scenario {
    let mut s = composer(
        name,
        Some(Draft {
            text: text.into(),
            typed: true,
            ..Default::default()
        }),
    );
    for (id, channel) in [("C2", "design"), ("C3", "general-chat"), ("C4", "releases")] {
        s.provider.add_conversation(conv(id, channel));
    }
    // Custom emoji keep the emoji picker free of glyphs the test font lacks.
    s.custom_emoji_capability = true;
    for code in ["partyparrot", "partyparty"] {
        s.provider.add_custom_emoji(CustomEmoji {
            shortcode: code.into(),
            image: ImageRef::Web("https://example.invalid/e.png".into()),
        });
    }
    s
}

/// The `@` picker with user groups among the people: handle, name and size.
fn composer_mention_groups() -> Scenario {
    let s = composer_picker("composer_mention_groups", "Ping @de");
    for (id, handle, name, count, mine) in [
        ("S1", "design", "Design crew", 9, true),
        ("S2", "desktop", "Desktop app", 4, false),
    ] {
        s.provider.add_user_group(domain::UserGroup {
            id: id.into(),
            handle: handle.into(),
            name: name.into(),
            member_count: count,
            is_member: mine,
            description: format!("{name}: the people who make it").into(),
        });
        s.provider.add_user_group_members(
            id,
            ["u1", "u2", "u3"].map(domain::test_support::uid).to_vec(),
        );
    }
    s
}

/// Files staged on the draft: one uploading with a percentage, one ready, one failed.
fn composer_clip(name: &'static str, stage: ClipStage) -> Scenario {
    composer(
        name,
        Some(Draft {
            clip: Some(stage),
            ..Default::default()
        }),
    )
}

fn composer_record_button() -> Scenario {
    composer_clip("composer_record_button", ClipStage::Button)
}

fn composer_clip_recorder() -> Scenario {
    composer_clip("composer_clip_recorder", ClipStage::Recording)
}

fn composer_clip_review() -> Scenario {
    composer_clip("composer_clip_review", ClipStage::Review)
}

fn composer_clip_denied() -> Scenario {
    composer_clip("composer_clip_denied", ClipStage::Denied)
}

fn composer_clip_recorder_kinds() -> Scenario {
    composer_clip("composer_clip_recorder_kinds", ClipStage::Kinds)
}

fn composer_clip_denied_screen() -> Scenario {
    composer_clip("composer_clip_denied_screen", ClipStage::DeniedScreen)
}

fn composer_attachments() -> Scenario {
    let mut s = composer(
        "composer_attachments",
        Some(Draft {
            text: "Before and after for the dark sidebar, plus the tokens.".into(),
            ..Default::default()
        }),
    );
    s.uploads = vec![
        ("sidebar-dark.png".into(), UploadState::Progress(0.64)),
        ("parla.tokens.json".into(), UploadState::Ready),
        ("walkthrough.mov".into(), UploadState::Failed),
    ];
    s
}

fn files(name: &'static str, uploads: Vec<(String, UploadState)>) -> Scenario {
    let mut image = from("C1", &at(T0, 1), "u2", "Screenshot attached.");
    image.files = Arc::from([file(
        "F1",
        "screenshot.png",
        "image/png",
        48_000,
        FileKind::Image,
    )]);
    let mut pdf = from("C1", &at(T0 + 30, 1), "u3", "Quarterly report.");
    pdf.files = Arc::from([file(
        "F2",
        "report-q3.pdf",
        "application/pdf",
        2_400_000,
        FileKind::Pdf,
    )]);
    let mut other = from("C1", &at(T0 + 60, 1), "u4", "Raw export.");
    other.files = Arc::from([file(
        "F3",
        "export.bin",
        "application/octet-stream",
        12_345,
        FileKind::Other,
    )]);
    let mut s = general(name, vec![image, pdf, other]);
    s.uploads = uploads;
    s
}

/// An image and a PDF whose previews fill their cards' width; the PDF is last
/// so the top of its page is in view.
fn timeline_file_previews() -> Scenario {
    let preview = |id: &str, name: &str, mime: &str, kind, w: u32, h: u32| {
        let mut f = file(id, name, mime, 52_000, kind);
        f.thumbs = Arc::from([domain::Rendition {
            url: domain::RemoteUrl(Arc::from(format!(
                "https://avatars.example.test/page-{w}x{h}"
            ))),
            width: w,
            height: h,
        }]);
        f
    };
    let mut image = from("C1", &at(T0, 1), "u2", "The header alone.");
    image.files = Arc::from([preview(
        "F2",
        "header.png",
        "image/png",
        FileKind::Image,
        720,
        200,
    )]);
    let mut pdf = from("C1", &at(T0 + 30, 1), "u3", "And the signed form.");
    pdf.files = Arc::from([preview(
        "F1",
        "registration-form.pdf",
        "application/pdf",
        FileKind::Pdf,
        400,
        560,
    )]);
    let mut s = general("timeline_file_previews", vec![image, pdf]);
    s.images_inline = true;
    s
}

/// A message with several attachments: the header and one row of tiles that
/// overflows, with images, a PDF and a binary export.
fn timeline_attachment_strip() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u2", "Screens from the review.");
    // Thumbnails are the harness's generated pictures, so cropping shows.
    let image = |id: &str, name: &str| {
        let mut f = file(id, name, "image/png", 48_000, FileKind::Image);
        f.thumbs = Arc::from([domain::Rendition {
            url: domain::RemoteUrl(Arc::from(format!(
                "https://avatars.example.test/edge-wide-{id}"
            ))),
            width: 360,
            height: 240,
        }]);
        f
    };
    m.files = Arc::from([
        image("F1", "sidebar.png"),
        image("F2", "composer.png"),
        file(
            "F3",
            "report-q3.pdf",
            "application/pdf",
            2_400_000,
            FileKind::Pdf,
        ),
        file(
            "F4",
            "export.bin",
            "application/octet-stream",
            12_345,
            FileKind::Other,
        ),
        image("F5", "thread.png"),
        image("F6", "settings.png"),
    ]);
    // Every file can be saved, so the header offers Download all.
    m.files = m
        .files
        .iter()
        .cloned()
        .map(|mut f| {
            f.download = Some(domain::RemoteUrl(Arc::from(format!(
                "https://files.example.test/{}",
                f.name
            ))));
            f
        })
        .collect();
    let mut s = general("timeline_attachment_strip", vec![m]);
    s.images_inline = true;
    s
}

/// A List file in its viewer window: the sample list (text, people, dates,
/// choices, a check box, numbers and links) as a table.
fn list_view() -> Scenario {
    let mut s = general(
        "list_view",
        vec![from("C1", &at(T0, 1), "u2", "The tracker is up to date.")],
    );
    s.provider.add_member(member("U1", "Ana Reyes"));
    s.provider.add_member(member("U2", "Ben Okafor"));
    let mut list = domain::test_support::sample_list("L1");
    // The list is shared in `#general`, so the header names it.
    list.channels = vec![cid("C1")];
    // Dates around the frozen clock (2023-11-16): an overdue one, a done one
    // that is not, today and tomorrow.
    for (row, date) in [
        (0, "2023-11-10"),
        (1, "2023-11-01"),
        (2, "2023-11-16"),
        (4, "2023-11-17"),
    ] {
        list.rows[row].cells[2] = domain::ListCell::Date(date.into());
    }
    s.list = Some(list);
    s
}

/// `#general`'s Files tab: the files of its messages, newest first (an
/// image, a PDF, a binary export, a snippet in a thread and a clip), or its
/// empty state when no message has a file.
fn files_tab(name: &'static str, with_files: bool) -> Scenario {
    let mut s = if with_files {
        let base = files(name, Vec::new());
        let mut snippet = from("C1", &at(T0 + 90, 1), "u2", "The resolver.");
        let mut f = file(
            "F4",
            "resolve_tokens.rs",
            "text/plain",
            1_400,
            FileKind::Snippet,
        );
        f.title = Some(Arc::from("resolve_tokens.rs"));
        snippet.files = Arc::from([f]);
        let mut clip = from("C1", &at(T0 + 120, 1), "u3", "Walkthrough.");
        clip.files = Arc::from([file(
            "F5",
            "walkthrough.mp4",
            "video/mp4",
            8_200_000,
            FileKind::Video,
        )]);
        base.provider.add_messages(&cid("C1"), vec![snippet, clip]);
        base
    } else {
        general(
            name,
            vec![from("C1", &at(T0, 1), "u2", "No attachments here yet.")],
        )
    };
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s.files_tab = true;
    s
}

/// `#general`'s Canvas tab: the channel's canvas (`sample_canvas`) read-only,
/// in place of the messages.
fn canvas_tab(name: &'static str) -> Scenario {
    let mut s = general(
        name,
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "The handbook is pinned as a canvas.",
        )],
    );
    let canvas = domain::test_support::sample_canvas("F9");
    s.provider.add_canvas(Some(&cid("C1")), canvas.clone());
    s.canvas = Some(canvas);
    s.canvas_tab = true;
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: None,
    });
    s
}

/// The workspace Files page: every file of the workspace, newest first, with
/// the type and person filters closed.
fn files_page(name: &'static str) -> Scenario {
    let mut s = files_tab(name, true);
    s.files_tab = false;
    s.files_page = true;
    s
}

/// Rust source of `lines` lines, for the snippet scenarios.
fn rust_source(lines: usize) -> String {
    let head = [
        "// Resolve a theme's parla object, falling back to interface tokens.",
        "pub fn resolve(appearance: Appearance, colors: &ThemeColors) -> ParlaTokens {",
        "    let d = LogoTokens::defaults(appearance);",
        "    ParlaTokens {",
        "        sidebar_background: o.sidebar_background.unwrap_or(colors.panel_background),",
        "        sidebar_text: o.sidebar_text.unwrap_or(colors.text),",
        "        presence_away: o.presence_away.unwrap_or(status.warning),",
        "        logo: LogoTokens { background: o.logo_background.unwrap_or(d.background) },",
    ];
    let mut out: Vec<String> = head.iter().map(|l| l.to_string()).collect();
    while out.len() + 2 < lines {
        out.push(format!(
            "        token_{}: o.token_{}.unwrap_or(colors.text),",
            out.len(),
            out.len()
        ));
    }
    out.push("    }".into());
    out.push("}".into());
    out.join("\n")
}

/// A snippet message in the timeline, collapsed or expanded; `copied` shows
/// its Copy button confirming ("Copied", a check).
fn snippet_card(name: &'static str, expanded: bool) -> Scenario {
    snippet_card_with(name, expanded, false)
}

fn snippet_card_with(name: &'static str, expanded: bool, copied: bool) -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u2", "shared a snippet");
    let mut f = file(
        "F1",
        "resolve_tokens.rs",
        "text/plain",
        1_400,
        FileKind::Snippet,
    );
    f.preview = Some(Arc::from(rust_source(14).as_str()));
    // The provider's preview is the whole file.
    f.lines = Some(14);
    m.files = Arc::from([f]);
    let mut s = general(name, vec![m]);
    if expanded {
        s.expanded_snippets = vec!["F1"];
    }
    if copied {
        s.copied = vec!["F1"];
    }
    s
}

/// A source file shared as a file, not a snippet: a code card with its
/// language and size and the first lines (board CodeFiles).
fn code_file_card() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u2", "the loader we talked about");
    let mut f = file(
        "F1",
        "theme_loader.rs",
        "text/plain",
        6_100,
        FileKind::Other,
    );
    f.preview = Some(Arc::from(rust_source(14).as_str()));
    f.lines = Some(180);
    m.files = Arc::from([f]);
    general("code_file_card", vec![m])
}

/// A shared patch: the header counts its changes, added and removed lines
/// sit on the soft success and danger grounds (board CodeFiles).
fn snippet_diff() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u2", "the fix for the sidebar order");
    let mut f = file(
        "F1",
        "sidebar-order.patch",
        "text/plain",
        620,
        FileKind::Snippet,
    );
    let patch = r#"diff --git a/src/sidebar.rs b/src/sidebar.rs
--- a/src/sidebar.rs
+++ b/src/sidebar.rs
@@ -40,7 +40,8 @@ fn sort(rows: &mut [Row]) {
     rows.sort_by(|a, b| {
-        a.name.cmp(&b.name)
-            .then(a.id.cmp(&b.id))
+        a.starred.cmp(&b.starred).reverse()
+            .then(a.name.cmp(&b.name))
+            .then(a.id.cmp(&b.id))
     });
 }"#;
    f.preview = Some(Arc::from(patch));
    f.lines = Some(12);
    m.files = Arc::from([f]);
    let mut s = general("snippet_diff", vec![m]);
    s.expanded_snippets = vec!["F1"];
    s
}

/// A clip open in the timeline, paused with its controls showing.
#[derive(Clone, Debug)]
pub struct StagedClip {
    /// The clip's file id.
    pub file: &'static str,
    pub position_ms: u64,
    /// Steps from normal speed through [`components::clip::SPEEDS`]
    /// (1.25x, 1.5x, 2x, 0.75x).
    pub speed_steps: usize,
    /// The speed menu is open.
    pub speed_menu: bool,
    pub volume: f32,
    /// Captions turned on, loaded from this WebVTT text.
    pub captions: Option<&'static str>,
    /// The seek bar has keyboard focus (its ring shows).
    pub focus_seek: bool,
}

/// A paused video clip with its controls: seek bar, time, 1.5x speed, volume
/// and the caption showing at the position.
fn clip_controls() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u3", "Walkthrough of the new sidebar.");
    let mut f = file(
        "F7",
        "walkthrough.mp4",
        "video/mp4",
        8_200_000,
        FileKind::Video,
    );
    f.video = Some(domain::VideoInfo {
        mp4_low: Some(domain::RemoteUrl(Arc::from(
            "https://files.example/low.mp4",
        ))),
        mp4: None,
        poster: Some(domain::Rendition {
            url: domain::RemoteUrl(Arc::from("https://files.example/poster.png")),
            width: 320,
            height: 180,
        }),
        duration_ms: Some(95_000),
        vtt: Some(domain::RemoteUrl(Arc::from(
            "https://files.example/clip.vtt",
        ))),
        ..Default::default()
    });
    m.files = Arc::from([f]);
    let mut s = general("clip_controls", vec![m]);
    s.clip = Some(StagedClip {
        file: "F7",
        position_ms: 32_000,
        speed_steps: 2,
        volume: 0.6,
        captions: Some(
            "WEBVTT\n\n00:12.000 --> 00:18.000\nHere is the new sidebar.\n\n00:22.000 --> 00:29.000\nStarred channels stay at the top.\n\n00:30.000 --> 00:36.000\nThe sidebar keeps your sections where you left them.\n\n00:41.000 --> 00:47.000\nDrag a channel to move it between sections.\n",
        ),
        focus_seek: true,
        speed_menu: false,
    });
    s
}

/// An uploaded video (not a recorded clip) as its compact row: poster with
/// the length, "48 MB · MP4 · 1080p", Play inline and Download.
fn video_upload() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u3", "Recording from the third session.");
    let mut f = file(
        "F8",
        "usability-session-3.mp4",
        "video/mp4",
        48 * 1024 * 1024,
        FileKind::Video,
    );
    f.video = Some(domain::VideoInfo {
        mp4: Some(domain::RemoteUrl(Arc::from(
            "https://files.example/session.mp4",
        ))),
        duration_ms: Some(125_000),
        uploaded: true,
        height: Some(1080),
        ..Default::default()
    });
    m.files = Arc::from([f]);
    general("video_upload", vec![m])
}

/// A voice clip (audio) at its poster: one compact row, no picture area.
fn audio_clip() -> Scenario {
    let mut m = from("C1", &at(T0, 1), "u3", "Voice note about the release.");
    m.files = Arc::from([voice_note()]);
    general("audio_clip", vec![m])
}

fn voice_note() -> domain::FileRef {
    let mut f = file(
        "F9",
        "voice-note.m4a",
        "audio/mp4",
        412_000,
        FileKind::Audio,
    );
    f.video = Some(domain::VideoInfo {
        mp4: Some(domain::RemoteUrl(Arc::from(
            "https://files.example/voice.m4a",
        ))),
        duration_ms: Some(42_000),
        ..Default::default()
    });
    f
}

/// The same voice clip open and paused: seek bar and controls under its name.
fn audio_clip_open() -> Scenario {
    let mut s = audio_clip();
    s.name = "audio_clip_open";
    s.clip = Some(StagedClip {
        file: "F9",
        position_ms: 14_000,
        speed_steps: 0,
        speed_menu: false,
        volume: 0.6,
        captions: None,
        focus_seek: false,
    });
    s
}

/// An open audio clip in a message with no text, its actions menu and hover
/// bar open: both draw above the player (PAR-163).
fn audio_clip_menu() -> Scenario {
    let clip = audio_clip_open().clip;
    let before = from("C1", &at(T0, 0), "u3", "Voice note about the release.");
    let mut m = from("C1", &at(T0, 1), "u3", "");
    m.files = Arc::from([voice_note()]);
    let ts = m.id.ts.clone();
    let mut s = general("audio_clip_menu", vec![before, m]);
    s.clip = clip;
    s.collections = Some(Collections {
        menu: Some(ts),
        ..Default::default()
    });
    s
}

/// One attachment under a grouped line of text, for the hover bar's tooltip
/// shots: `kind` is `audio` (an open player), `video`, `image` or `file`.
pub fn tooltip_over(name: &'static str, kind: &str) -> Scenario {
    let before = from("C1", &at(T0, 0), "u3", "Two things about the release.");
    let mut m = from("C1", &at(T0, 1), "u3", "Here it is.");
    let attachment = match kind {
        "audio" => voice_note(),
        "video" => file(
            "F6",
            "walkthrough.mp4",
            "video/mp4",
            8_100_000,
            FileKind::Video,
        ),
        "image" => file("F8", "diagram.png", "image/png", 240_000, FileKind::Image),
        _ => file(
            "F7",
            "notes.zip",
            "application/zip",
            52_000,
            FileKind::Other,
        ),
    };
    let mut attachment = attachment;
    if kind == "video" {
        attachment.video = Some(domain::VideoInfo {
            mp4_low: Some(domain::RemoteUrl(Arc::from(
                "https://files.example/low.mp4",
            ))),
            duration_ms: Some(95_000),
            ..Default::default()
        });
    }
    m.files = Arc::from([attachment]);
    let mut s = general(name, vec![before, m]);
    if kind == "audio" {
        s.clip = audio_clip_open().clip;
    }
    s
}

/// The same clip with its speed menu open (0.75x to 2x, 1.5x checked).
fn clip_speed_menu() -> Scenario {
    let mut s = clip_controls();
    s.name = "clip_speed_menu";
    if let Some(c) = s.clip.as_mut() {
        c.speed_menu = true;
        c.focus_seek = false;
    }
    s
}

/// A long paste held back, with the snippet offer open over the composer.
fn composer_snippet_offer() -> Scenario {
    composer(
        "composer_snippet_offer",
        Some(Draft {
            snippet_paste: Some(rust_source(42)),
            ..Default::default()
        }),
    )
}

/// The snippet dialog with its language list open (focus in its filter).
fn composer_snippet_languages() -> Scenario {
    composer(
        "composer_snippet_languages",
        Some(Draft {
            snippet_paste: Some(rust_source(42)),
            snippet_languages: true,
            ..Default::default()
        }),
    )
}

fn banner(name: &'static str, kind: Banner) -> Scenario {
    let mut s = general(name, vec![from("C1", &at(T0, 1), "u2", "Anyone there?")]);
    s.banner = Some(kind);
    s
}

/// The main window with a plugin's permission toast (the host pushes it).
fn plugin_denied_toast() -> Scenario {
    general(
        "plugin_denied_toast",
        vec![from("C1", &at(T0, 1), "u2", "Anyone there?")],
    )
}

/// The main window with the toast stack (the host pushes the toasts).
fn toast_stack() -> Scenario {
    general(
        "toast_stack",
        vec![
            from("C1", &at(T0, 1), "u2", "Anyone there?"),
            from(
                "C1",
                &at(T0, 2),
                "u2",
                "Here is the link to the design review.",
            ),
        ],
    )
}

fn empty_conversation() -> Scenario {
    general("empty_conversation", Vec::new())
}

/// The first history page is still in flight: the skeleton.
fn timeline_loading() -> Scenario {
    let mut s = general("timeline_loading", Vec::new());
    s.history = LoadStage::Loading;
    s
}

/// The thread's replies are still in flight.
fn thread_loading() -> Scenario {
    let mut s = thread_open();
    s.name = "thread_loading";
    s.replies = LoadStage::Loading;
    s
}

/// The thread's replies failed to load.
fn thread_load_error() -> Scenario {
    let mut s = thread_open();
    s.name = "thread_load_error";
    s.replies = LoadStage::Failed;
    s
}

/// The first history page failed: the message and Retry.
fn timeline_load_error() -> Scenario {
    let mut s = general("timeline_load_error", Vec::new());
    s.history = LoadStage::Failed;
    s
}

/// A workspace with `#general` open and 26 conversations in "Direct messages",
/// four of them unread or open beyond the recent ones. Collapsed, the section
/// ends in "Show more"; expanded, in "Show fewer".
fn dm_section(name: &'static str, expanded: bool) -> Scenario {
    let p = base();
    p.add_conversation(conv("C1", "general"));
    let people = ["Ana Reyes", "Ben Okafor", "Cy Lindqvist"];
    for i in 0..26usize {
        let mut d = conv(&format!("D{i:02}"), people[i % 3]);
        d.kind = ConversationKind::Direct;
        d.peer = Some(uid(["u2", "u3", "u4"][i % 3]));
        // The higher the number, the newer the last message.
        d.latest = Some(MessageTs(Arc::from(at(T0 + 60 * i as u64, 1))));
        // An old unread conversation stays listed when collapsed.
        d.unread = i == 1;
        p.add_conversation(d);
    }
    // The oldest conversation is open: the list scrolls to it, which keeps
    // it listed when collapsed and brings the last row into view.
    p.add_message(from("D00", &at(T0, 2), "u2", "See you on Monday."));
    let mut s = scenario(name, p);
    s.open = Some(cid("D00"));
    s.dms_expanded = expanded;
    s
}

/// The expanded DM list scrolled to its last row under a pinned Scheduled
/// row: the list is cut under the hairline that ends the pinned rows, never
/// drawn over them (PAR-127).
fn sidebar_pinned_scrolled() -> Scenario {
    let mut s = dm_section("sidebar_pinned_scrolled", true);
    s.scheduled = Some(Scheduled::default());
    s
}

fn long_names() -> Scenario {
    let p = base();
    let long = "a-very-long-channel-name-that-must-be-cut-with-an-ellipsis-at-the-column-edge";
    p.add_conversation(conv("C1", long));
    let mut dm = conv("D1", "Bartholomew Featherstonehaugh-Cholmondeley the Third");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    dm.unread = true;
    dm.mentions = 12;
    p.add_conversation(dm);
    p.add_member(member(
        "u5",
        "Bartholomew Featherstonehaugh-Cholmondeley the Third",
    ));
    p.add_message(from(
        "C1",
        &at(T0, 1),
        "u5",
        "A message from a person with a very long display name, with an unbroken token: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ));
    let mut s = scenario("long_names", p);
    s.open = Some(cid("C1"));
    s
}

/// Authors, a replier and a bot missing from the directory: the session looks
/// them up; one cannot be resolved and reads as the neutral placeholder.
fn unresolved_names() -> Scenario {
    let mut s = scenario(
        "unresolved_names",
        domain::test_support::fixture::unresolved_names_workspace(),
    );
    s.open = Some(cid("C1"));
    s
}

/// The rail with the workspace icon, and a header whose topic links a channel
/// and a person: `#random` and `@Ana` in the topic read as links.
fn rail_and_header() -> Scenario {
    let p = base();
    let mut c = conv("C1", "general");
    c.topic = Arc::from("Release talk, see #random and ping @Ana for the plan");
    c.member_count = Some(42);
    p.add_conversation(c);
    p.add_conversation(conv("C2", "random"));
    p.add_messages(
        &cid("C1"),
        vec![from(
            "C1",
            &at(T0, 1),
            "u2",
            "The topic above links to the other channel.",
        )],
    );
    let mut s = scenario("rail_and_header", p);
    s.open = Some(cid("C1"));
    s.chrome = Some(Chrome {
        me: false,
        icon: Some(ImageRef::Web(
            "https://example.invalid/team-icon.png".into(),
        )),
        rail: None,
    });
    s
}

fn rail_ws(
    id: &str,
    name: &str,
    mentions: u32,
    unread: bool,
    active: bool,
) -> components::rail::RailWorkspace {
    components::rail::RailWorkspace {
        key: settings::WorkspaceKey::new("fake", id),
        name: name.to_string().into(),
        icon: None,
        initials: components::badge::initials(name).into(),
        mentions,
        unread,
        active,
        expired: false,
        lean: false,
        paused: false,
        accent: None,
        elsewhere: false,
        pinned: false,
    }
}

/// Three workspaces on the rail: the active one with an accent, one with
/// mentions, one with an expired session that went lean.
fn rail_multi() -> Scenario {
    let mut s = rail_and_header();
    s.name = "rail_multi";
    let mut a = rail_ws("w1", "Example Workspace", 0, false, true);
    a.accent = components::rail::parse_accent("#3b82f6");
    let b = rail_ws("w2", "Globex Labs", 4, true, false);
    let mut c = rail_ws("w3", "Initech", 0, true, false);
    c.expired = true;
    c.lean = true;
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: Some(
            [a, b, c]
                .into_iter()
                .map(components::rail::RailItem::Workspace)
                .collect::<Vec<_>>()
                .into(),
        ),
    });
    s
}

/// Two conversations side by side, the right pane focused (split-panes.md,
/// mockup 2).
fn split_two() -> Scenario {
    let mut s = rail_and_header();
    s.name = "split_two";
    s.provider.add_messages(
        &cid("C2"),
        vec![from("C2", &at(T0, 2), "u3", "Can you review the notes?")],
    );
    s.split = Some(cid("C2"));
    s
}

/// The right pane opens: part way, its ground still covers it from the divider
/// to the moving line (motion.md, Pane split).
fn split_opening() -> Scenario {
    let mut s = split_two();
    s.name = "split_opening";
    s.pane_ground = Some(components::pane_ground::PaneGround {
        axis: gpui::Axis::Horizontal,
        across: (0.0, 1.0),
        line: 0.7,
        rest: 0.5,
        opening: true,
    });
    s
}

/// A thread in a pane of its own above a second conversation, the latter
/// focused (split-panes.md, mockup 3).
fn split_thread() -> Scenario {
    let mut s = split_two();
    s.name = "split_thread";
    let root_ts = at(T0 + 300, 3);
    let mut root = from("C1", &root_ts, "u2", "Shipping today.");
    root.reply_count = 2;
    let mut r1 = from("C1", &at(T0 + 360, 1), "u3", "Which build?");
    r1.thread_root = Some(ts(&root_ts));
    let mut r2 = from("C1", &at(T0 + 420, 1), "u2", "1.4.2");
    r2.thread_root = Some(ts(&root_ts));
    s.provider.add_messages(&cid("C1"), vec![root, r1, r2]);
    s.thread = Some(ts(&root_ts));
    s
}

/// Two panes of different workspaces, each header naming its own; the right
/// one, a long name, is cut before its conversation.
fn split_workspaces() -> Scenario {
    let mut s = split_two();
    s.name = "split_workspaces";
    s.split = s.open.clone();
    s.split_workspaces = Some(["Northwind", "Contoso Trading and Logistics Europe"]);
    s
}

/// The focused pane of a split window zoomed to fill the centre.
fn split_zoomed() -> Scenario {
    let mut s = split_two();
    s.name = "split_zoomed";
    s.split_zoomed = true;
    s
}

/// A header dragged from the right pane over the left one.
fn split_drop_target() -> Scenario {
    let mut s = split_two();
    s.name = "split_drop_target";
    s.split_drop = true;
    s
}

/// The same rail in the second of two main windows (board MultiWindow): its
/// own workspace pinned, the one the other window shows dimmed.
fn rail_multi_window() -> Scenario {
    let mut s = rail_and_header();
    s.name = "rail_multi_window";
    let mut a = rail_ws("w1", "Example Workspace", 0, false, true);
    a.accent = components::rail::parse_accent("#3b82f6");
    a.pinned = true;
    let mut b = rail_ws("w2", "Globex Labs", 4, true, false);
    b.elsewhere = true;
    let c = rail_ws("w3", "Initech", 0, true, false);
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: Some(
            [a, b, c]
                .into_iter()
                .map(components::rail::RailItem::Workspace)
                .collect::<Vec<_>>()
                .into(),
        ),
    });
    s
}

fn tag(id: &str, name: &str, accent: Option<&str>) -> components::WorkspaceTag {
    components::WorkspaceTag {
        key: settings::WorkspaceKey::new("fake", id),
        name: name.to_string().into(),
        accent: accent.and_then(components::rail::parse_accent),
    }
}

fn unread_item(
    ws: components::WorkspaceTag,
    label: &str,
    unread: bool,
    mentions: u32,
) -> components::UnreadItem {
    components::UnreadItem {
        workspace: ws,
        conversation: cid(label),
        label: label.to_string().into(),
        kind: if label.starts_with('#') {
            domain::ConversationKind::Channel
        } else {
            domain::ConversationKind::Direct
        },
        muted: false,
        unread,
        mentions,
        latest: Some(ts("1700000100.000001")),
        last_read: None,
    }
}

/// "All unreads" with the newest unread messages under each held row.
fn all_unreads_previews() -> Scenario {
    let mut s = aggregate("all_unreads_previews", components::AggregateKind::Unreads);
    let line = |t: &str, who: &str, time: &str, text: &str| components::PreviewLine {
        id: mid("C9", t),
        author: who.to_string().into(),
        avatar: None,
        time: time.to_string().into(),
        text: text.to_string().into(),
        // The board's highlighted row: the one that mentions the user.
        mention: text.starts_with("@Me"),
    };
    if let Some(a) = s.aggregate.as_mut() {
        let (first, second) = (
            a.unreads[0].conversation.clone(),
            a.unreads[1].conversation.clone(),
        );
        a.previews.push((
            first,
            vec![
                line(
                    "1700000050.000001",
                    "Ana Reyes",
                    "10:02",
                    "Idle CPU is back under budget after the cursor blink fix.",
                ),
                line(
                    "1700000080.000001",
                    "Ben Okafor",
                    "10:14",
                    "The release candidate is building; the signed image lands in #launch.",
                ),
                line(
                    "1700000100.000001",
                    "Cy Lindqvist",
                    "10:20",
                    "@Me can you own the scroll pass before Friday?",
                ),
                // Past the fold: the group offers "Show 1 more message".
                line(
                    "1700000100.000002",
                    "Ana Reyes",
                    "10:24",
                    "Numbers are in the pull request.",
                ),
            ],
        ));
        a.previews.push((
            second,
            vec![line(
                "1700000090.000001",
                "Ana Reyes",
                "10:33",
                "Coffee after the design crit? I want to show you the accent picker.",
            )],
        ));
    }
    s
}

/// The three-workspace rail with a cross-workspace view of `kind` in the centre.
fn aggregate(name: &'static str, kind: components::AggregateKind) -> Scenario {
    let mut s = rail_multi();
    s.name = name;
    let (a, b, c) = (
        tag("w1", "Example Workspace", Some("#3b82f6")),
        tag("w2", "Globex Labs", None),
        tag("w3", "Initech", None),
    );
    let line = |t: &str, who: &str, text: &str| components::MentionLine {
        id: mid("C9", t),
        author: who.to_string().into(),
        text: text.to_string().into(),
    };
    let sched = |ws: &components::WorkspaceTag,
                 id: &str,
                 to: &str,
                 text: &str,
                 at: u64,
                 st: Option<domain::LocalScheduleState>| {
        components::ScheduledItem {
            workspace: ws.clone(),
            id: domain::ScheduleId(Arc::from(id)),
            conversation: to.to_string().into(),
            text: text.to_string().into(),
            post_at: at as i64,
            local: st.is_some(),
            state: st,
        }
    };
    s.aggregate = Some(Box::new(Aggregate {
        kind,
        unreads: vec![
            unread_item(b.clone(), "#launch", true, 3),
            unread_item(a.clone(), "#general", true, 0),
            unread_item(b.clone(), "#support", true, 0),
            unread_item(c.clone(), "#random", true, 0),
        ],
        mentions: vec![
            components::MentionItem {
                row: unread_item(a.clone(), "#general", true, 2),
                messages: vec![
                    line(
                        "1700000090.000001",
                        "Ana Reyes",
                        "@Me can you review the release notes?",
                    ),
                    line("1700000050.000001", "Ben Okafor", "Thanks @Me, merged."),
                ],
            },
            components::MentionItem {
                row: unread_item(c.clone(), "#ops", true, 1),
                messages: vec![],
            },
        ],
        scheduled: vec![
            sched(
                &a,
                "S1",
                "#general",
                "Standup notes go out first thing",
                NOW_SECS + 10 * 3_600,
                None,
            ),
            sched(
                &b,
                "L1",
                "#launch",
                "Design review slides attached",
                NOW_SECS + 10 * 3_600 + 1_800,
                Some(domain::LocalScheduleState::Pending),
            ),
            sched(
                &c,
                "S2",
                "#random",
                "Reminder: freeze starts Monday",
                NOW_SECS + 2 * DAY,
                None,
            ),
        ],
        confirm: false,
        previews: Vec::new(),
        counts: [
            ("#general", 4, false),
            ("#support", 2, false),
            ("#random", 6, true),
        ]
        .into_iter()
        .map(|(label, count, partial)| {
            let id = unread_item(a.clone(), label, true, 0).conversation;
            (id, domain::HeldUnread { count, partial })
        })
        .collect(),
        later: Vec::new(),
        activity: Vec::new(),
    }));
    s
}

/// The Activity view's All tab: a reaction, a mention with its text, an
/// invitation, a thread, a direct message and an app item, read and unread,
/// from two workspaces.
fn all_activity() -> Scenario {
    use domain::ActivityKind as K;
    let mut s = aggregate("all_activity", components::AggregateKind::Activity);
    let (a, b) = (
        tag("w1", "Example Workspace", Some("#3b82f6")),
        tag("w2", "Globex Labs", None),
    );
    let row = |ws: &components::WorkspaceTag,
               key: &str,
               kind: K,
               ago: u64,
               unread: bool,
               conversation: &str,
               actor: Option<&str>| components::ActivityRow {
        workspace: ws.clone(),
        key: Arc::from(key),
        kind,
        unread,
        at: (NOW_SECS - ago) as i64,
        conversation: conversation.to_string().into(),
        actor: actor.map(|n| n.to_string().into()),
        reaction: None,
        text: None,
        count: 0,
        target: components::AggregateTarget::Message(mid(
            "C9",
            &format!("{}.000001", NOW_SECS - ago),
        )),
    };
    let mut reaction = row(
        &a,
        "r1",
        K::Reaction,
        300,
        true,
        "#general",
        Some("Ana Reyes"),
    );
    reaction.reaction = Some("tada".into());
    let mut mention = row(
        &a,
        "m1",
        K::Mention,
        900,
        true,
        "#launch",
        Some("Ben Okafor"),
    );
    mention.text = Some("@Me can you review the release notes before noon?".into());
    let mut invite = row(
        &b,
        "i1",
        K::Invite,
        3_600,
        false,
        "#field-notes",
        Some("Dana Kim"),
    );
    invite.target =
        components::AggregateTarget::Conversation(domain::ConversationId(Arc::from("C9")));
    let mut thread = row(&b, "t1", K::Thread, 5_400, true, "#support", None);
    thread.count = 3;
    let mut dm = row(
        &a,
        "d1",
        K::DirectMessage,
        7_200,
        false,
        "Ana Reyes",
        Some("Ana Reyes"),
    );
    dm.count = 2;
    let app = row(&b, "p1", K::App, DAY / 2, false, "#alerts", None);
    if let Some(agg) = s.aggregate.as_mut() {
        agg.activity = vec![reaction, mention, invite, thread, dm, app];
    }
    s
}

/// "All unreads" at the window's minimum width: the header actions wrap.
fn all_unreads_narrow() -> Scenario {
    let mut s = aggregate("all_unreads_narrow", components::AggregateKind::Unreads);
    s.call_short = Some(themes::metrics::LAYOUT_WINDOW_MIN_WIDTH);
    s
}

/// "All unreads" in a wide window: the Later aside beside it, with every
/// workspace's saved items grouped by workspace, due ones first.
fn all_unreads_later() -> Scenario {
    let mut s = aggregate("all_unreads_later", components::AggregateKind::Unreads);
    let (a, b) = (
        tag("w1", "Example Workspace", Some("#3b82f6")),
        tag("w2", "Globex Labs", None),
    );
    let item = |ws: &components::WorkspaceTag,
                t: &str,
                who: &str,
                to: &str,
                text: &str,
                saved: u64,
                due: Option<u64>,
                done: bool| components::LaterItem {
        workspace: ws.clone(),
        preview: components::Preview {
            message: mid("C9", t),
            author: who.to_string().into(),
            text: text.to_string(),
            time: String::new(),
            loading: false,
        },
        conversation: to.to_string().into(),
        saved_at: saved as i64,
        due: due.map(|d| d as i64),
        done,
    };
    if let Some(agg) = s.aggregate.as_mut() {
        agg.later = vec![
            item(
                &a,
                "1700000010.000001",
                "Ana Reyes",
                "#design",
                "Sign off the sidebar contrast numbers.",
                NOW_SECS - DAY,
                Some(NOW_SECS - 1_800),
                false,
            ),
            item(
                &b,
                "1700000020.000001",
                "Dana Kim",
                "#field-notes",
                "Interview notes from the site visit.",
                NOW_SECS - 3_600,
                None,
                false,
            ),
            item(
                &a,
                "1700000030.000001",
                "Ben Okafor",
                "#launch",
                "Draft the release note for theme presets.",
                NOW_SECS - 2 * DAY,
                Some(NOW_SECS + DAY),
                false,
            ),
            item(
                &b,
                "1700000050.000001",
                "Dana Kim",
                "#support",
                "Closed: the export bug.",
                NOW_SECS - 600,
                None,
                true,
            ),
        ];
    }
    s
}

/// Notification controls: levels beside the sidebar rows, the paused strip,
/// the paused mark on the rail and the level on the header.
fn notify_controls() -> Scenario {
    let mut s = rail_and_header();
    s.name = "notify_controls";
    let p = &s.provider;
    p.add_conversation(conv("C3", "design"));
    p.add_conversation(conv("C4", "announcements"));
    let mut a = rail_ws("w1", "Example Workspace", 0, false, true);
    a.paused = true;
    let b = rail_ws("w2", "Globex Labs", 4, true, false);
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: Some(
            [a, b]
                .into_iter()
                .map(components::rail::RailItem::Workspace)
                .collect::<Vec<_>>()
                .into(),
        ),
    });
    let prefs = |level, muted| domain::ConversationPrefs { level, muted };
    s.notify = Some(NotifyStage {
        levels: vec![
            (cid("C1"), prefs(domain::NotifyLevel::Mentions, false)),
            (cid("C2"), prefs(domain::NotifyLevel::Default, true)),
            (cid("C3"), prefs(domain::NotifyLevel::All, false)),
            (cid("C4"), prefs(domain::NotifyLevel::Nothing, false)),
        ],
        paused_for: Some(30 * 60),
        ..Default::default()
    });
    s
}

/// The header bell's menu with every extra set: thread replies off, sound
/// off and a one-hour mute running (half an hour left).
fn notify_menu_extras() -> Scenario {
    let mut s = notify_controls();
    s.name = "notify_menu_extras";
    if let Some(n) = s.notify.as_mut() {
        n.extras = vec![(
            cid("C1"),
            domain::NotifyExtras {
                threads_off: true,
                sound_off: true,
                mute_until: Some(NOW_SECS as i64 + 30 * 60),
            },
        )];
    }
    s
}

/// The header bell's menu with the Sound select open as a submenu.
fn notify_menu_sound_open() -> Scenario {
    let mut s = notify_controls();
    s.name = "notify_menu_sound_open";
    s
}

/// The sidebar with one channel muted for an hour (the mute mark shows).
fn sidebar_timed_mute() -> Scenario {
    let mut s = sidebar_busy();
    s.name = "sidebar_timed_mute";
    s.notify = Some(NotifyStage {
        extras: vec![(
            cid("C2"),
            domain::NotifyExtras {
                mute_until: Some(NOW_SECS as i64 + 30 * 60),
                ..Default::default()
            },
        )],
        ..Default::default()
    });
    s
}

/// Two workspaces of one organisation grouped, then a standalone one with an
/// unread dot and a large mention count.
fn rail_org() -> Scenario {
    let mut s = rail_and_header();
    s.name = "rail_org";
    let a = rail_ws("w1", "Example Workspace", 0, false, true);
    let b = rail_ws("w2", "Example Support", 2, true, false);
    let c = rail_ws("w3", "Globex Labs", 120, true, false);
    let d = rail_ws("w4", "Initech", 0, true, false);
    s.chrome = Some(Chrome {
        me: false,
        icon: None,
        rail: Some(
            vec![
                components::rail::RailItem::Org {
                    name: "Example Org".into(),
                    children: vec![a, b],
                },
                components::rail::RailItem::Workspace(c),
                components::rail::RailItem::Workspace(d),
            ]
            .into(),
        ),
    });
    s
}

/// Every scenario, in a stable order; the names are the baseline names.
pub fn all() -> Vec<Scenario> {
    // The list is one array of every scenario, built on the stack before it
    // moves to the heap: in a debug build it does not fit the 1 MiB main
    // thread of Windows, which the retention oracle calls this from.
    std::thread::Builder::new()
        .stack_size(LIST_STACK_BYTES)
        .spawn(list)
        .expect("a thread to list the scenarios")
        .join()
        .expect("every scenario builds")
}

const LIST_STACK_BYTES: usize = 16 * 1024 * 1024;

fn list() -> Vec<Scenario> {
    vec![
        sign_in(),
        sign_in_form(),
        sign_in_error(),
        sign_in_waiting(),
        sign_in_other_host(),
        sign_in_other_host_long(),
        sign_in_long(),
        sign_in_form_long(),
        workspace_picker(),
        sidebar_busy(),
        sidebar_width_default(),
        sidebar_width_min(),
        sidebar_width_max(),
        sidebar_collapsed(),
        timeline_rich(),
        app_controls(),
        app_controls_emoji(),
        app_controls_attachment(),
        app_table_buttons(),
        app_form(),
        app_form_choices(),
        app_form_blocked(),
        app_form_long_list(),
        timeline_unread_divider(),
        timeline_date_menu(),
        timeline_markup(),
        message_selection(),
        timeline_bot_alert(),
        timeline_code_links(),
        timeline_app_card(),
        timeline_report(),
        timeline_charts(),
        timeline_report_tiles(),
        timeline_previews_collapsed(),
        shared_channel(),
        timeline_system_line(),
        timeline_states(),
        timeline_offline(),
        composer_session_expired(),
        timeline_selected(),
        timeline_enter_hint(),
        timeline_hover_grouped(),
        plugin_link_previews(),
        plugin_link_preview_loading(),
        plugin_link_preview_hover(),
        plugin_link_preview_repo("plugin_link_preview_repo", false),
        plugin_link_preview_repo("plugin_link_preview_repo_expanded", true),
        plugin_linear_previews(),
        plugin_linear_panel(),
        plugin_linear_panel_confirm(),
        plugin_notion_previews(),
        plugin_notion_panel(),
        plugin_notion_panel_confirm(),
        jira_preview_cards(),
        excalidraw_preview_cards(),
        gif_picker_loading(),
        plugin_panel(),
        plugin_panel_conversation(),
        plugin_panel_markdown(),
        plugin_panel_loading(),
        plugin_panel_slow(),
        plugin_panel_error(),
        reactions(),
        thread_open(),
        thread_file_preview(),
        thread_file_rows(),
        thread_broadcast_channel(),
        thread_broadcast_panel(),
        popout_thread(),
        composer_join(),
        composer_typing(),
        gif_picker_results(),
        gif_picker_setup_card(),
        gif_picker_install_card(),
        gif_picker_empty(),
        gif_picker_my_gifs(),
        gif_picker_choose_folder(),
        composer(
            "composer_multiline",
            Some(Draft {
                text: "First line\nSecond line\nThird line".into(),
                ..Default::default()
            }),
        ),
        composer(
            "composer_editing",
            Some(Draft {
                text: "Anything to add before we ship? (fixing a typo)".into(),
                editing: true,
                ..Default::default()
            }),
        ),
        composer(
            "composer_selection",
            Some(Draft {
                text: "Shipping on Friday, unless the review finds something".into(),
                select: Some(12..18),
                ..Default::default()
            }),
        ),
        composer(
            "composer_composing",
            Some(Draft {
                text: "Voy a cenar, ".into(),
                composing: Some("ñand".into()),
                ..Default::default()
            }),
        ),
        composer_attachments(),
        composer_record_button(),
        composer_clip_recorder(),
        composer_clip_review(),
        composer_clip_denied(),
        composer_clip_recorder_kinds(),
        composer_clip_denied_screen(),
        composer(
            "composer_slash_menu",
            Some(Draft {
                text: "/re".into(),
                typed: true,
                ..Default::default()
            }),
        ),
        composer(
            "composer_slash_all",
            Some(Draft {
                text: "/".into(),
                typed: true,
                ..Default::default()
            }),
        ),
        composer_slash_plugin(),
        composer_slash_app(),
        message_ephemeral_reply(),
        composer(
            "composer_link_editor",
            Some(Draft {
                text: "Notes are in the release docs".into(),
                select: Some(17..29),
                link_prompt: true,
                link_url: Some("https://example.com/release".into()),
                ..Default::default()
            }),
        ),
        composer(
            "composer_link_card",
            Some(Draft {
                text: "Notes are in the release docs".into(),
                spans: vec![domain::ComposedSpan {
                    range: 17..29,
                    inline: domain::Inline::Link {
                        url: "https://example.com/release".into(),
                        label: Some("release docs".into()),
                        style: Default::default(),
                    },
                }],
                select: Some(17..17),
                focus_input: true,
                ..Default::default()
            }),
        ),
        composer(
            "composer_emoji_button_picker",
            Some(Draft {
                text: "Shipping on Friday ".into(),
                emoji_picker: true,
                ..Default::default()
            }),
        ),
        composer_custom_emoji(),
        composer_live_formatting(),
        composer_code_blocks(),
        composer_code_language_search(),
        composer_scrolled(),
        composer_presend_check(),
        composer_plugin_slash_note(),
        composer_open_in_editor(),
        composer_send_later("composer_send_later_menu", SendLaterStage::Menu, true),
        composer_send_later(
            "composer_send_later_custom",
            SendLaterStage::CustomPast,
            false,
        ),
        scheduled_view("scheduled_view", false, None),
        scheduled_view("scheduled_long", true, None),
        scheduled_view("scheduled_edit", false, Some("S1")),
        scheduled_edit_time(),
        collections("message_actions_menu", CollectionsShow::Nothing, true),
        collections("pins_popover", CollectionsShow::Pins, false),
        collections("bookmarks_bar", CollectionsShow::Nothing, false),
        collections("bookmarks_bar_editing", CollectionsShow::Nothing, false),
        collections("later_view", CollectionsShow::Later, false),
        later_tab("later_view_in_progress", domain::SavedFilter::InProgress),
        later_tab("later_view_completed", domain::SavedFilter::Completed),
        collections("threads_view", CollectionsShow::Threads, false),
        reminders_view("reminders_view", false),
        drafts_view("drafts_view", false),
        drafts_view("drafts_empty", true),
        sidebar_sections_collapsed(),
        sidebar_custom_sections(),
        sidebar_organise(),
        sidebar_organise_short(),
        sidebar_section_menu(),
        sidebar_settings_popover(),
        reminders_view("reminders_empty", true),
        reminders_stage("reminder_edit", false, Some("R0"), None),
        reminders_stage("reminder_snooze_menu", false, None, Some("R0")),
        thread_followed(),
        profile_panel(),
        profile_panel_photo_wide(),
        profile_panel_photo_tall(),
        profile_panel_photo_wide_fit(),
        profile_panel_photo_tall_fit(),
        profile_panel_photo_wide_actual(),
        profile_panel_photo_tall_actual(),
        profile_panel_photo_menu(),
        profile_panel_own_photo_menu(),
        profile_load_error(),
        people_directory("people_directory", ""),
        people_directory("people_directory_empty_search", "zebra"),
        people_directory_groups(),
        group_panel("group_panel", false),
        group_panel("group_panel_loading", true),
        channel_details(
            "channel_details_about",
            components::DetailsTab::About,
            false,
        ),
        channel_details(
            "channel_details_members",
            components::DetailsTab::Members,
            false,
        ),
        channel_details(
            "channel_details_recent",
            components::DetailsTab::Members,
            true,
        ),
        // Recent authors only, with a provider that lists channel members:
        // Add people and "Show all 42 members" (board ChannelDetails).
        channel_details_with(
            "channel_details_show_all",
            components::DetailsTab::Members,
            true,
            true,
        ),
        profile_pictures(),
        people_directory_pictures(),
        presence_dots(),
        live_call_awareness("live_call_awareness", false),
        live_call_awareness("live_call_self_in", true),
        live_call_card_in_call(),
        live_call_web("live_call_web_meeting", WebCallShot::Meeting),
        live_call_web("live_call_web_audience", WebCallShot::Audience),
        live_call_web("live_call_web_on_stage", WebCallShot::OnStage),
        webinar_web("webinar_hand_raised", WebinarShot::HandUp),
        webinar_web("webinar_attendees_empty", WebinarShot::Empty),
        webinar_web("webinar_attendees", WebinarShot::Hands),
        call_pill("call_pill", PillShot::Closed),
        call_pill("call_pill_open", PillShot::Open),
        call_pill("call_pill_connecting", PillShot::Connecting),
        call_pill("call_pill_devices", PillShot::Devices),
        call_pill_short(
            "call_pill_devices_short",
            themes::metrics::LAYOUT_WINDOW_MIN_WIDTH,
            PillShot::Devices,
        ),
        call_pill_short(
            "call_pill_lost",
            themes::metrics::LAYOUT_WINDOW_MIN_WIDTH,
            PillShot::Lost,
        ),
        call_pill_short(
            "call_pill_narrow",
            themes::metrics::LAYOUT_WINDOW_MIN_WIDTH,
            PillShot::Closed,
        ),
        call_pill_short(
            "call_pill_narrow_960",
            gpui::px(crate::harness::LOGICAL_W),
            PillShot::Closed,
        ),
        titlebar_call("titlebar_call_wide"),
        titlebar_call("titlebar_call_narrow"),
        call_window_screen(),
        call_window_live_call(),
        call_window_ringing(),
        call_window_gestures(),
        call_window_avatars(),
        call_window_tall("call_window_tall_1", 1),
        call_window_tall("call_window_tall_2", 2),
        call_window_tall("call_window_tall_3", 3),
        call_window_speaker(),
        call_window_on_top(),
        call_window_chat(),
        call_mini_window(),
        call_share_picker(),
        call_share_picker_window(),
        call_share_picker_window_short(),
        call_share_picker_region(),
        region_overlay_hint(),
        region_overlay_selection(),
        call_share_presenting(),
        call_share_presenting_paused(),
        call_share_presenting_region(),
        live_call_start(),
        channel_admin(
            "channel_create",
            AdminStage::Create {
                name: "Launch Plan",
                private: false,
                error: None,
            },
        ),
        channel_admin(
            "channel_create_error",
            AdminStage::Create {
                name: "general",
                private: true,
                error: Some("That name is already taken by a channel, a person or a user group."),
            },
        ),
        channel_admin("channel_browser", browse_stage()),
        channel_admin(
            "channel_edit",
            AdminStage::Edit {
                name: "general",
                topic: "Weekly notes and launch dates",
                purpose: "Company wide news and announcements",
            },
        ),
        channel_admin("channel_invite", invite_stage()),
        channel_admin("new_message_group", new_message_stage()),
        channel_admin("group_add_people", group_add_stage()),
        channel_admin(
            "app_control_confirm",
            AdminStage::AppControl {
                title: "Cancel this booking?",
                text: "The room is released and everyone invited is told.",
                ok: "Cancel booking",
                dismiss: "Keep it",
            },
        ),
        channel_admin(
            "channel_leave_confirm",
            AdminStage::Confirm {
                title: "Leave #general?",
                body: "You can join again from Browse channels.",
                ok: "Leave",
                danger: false,
                icon: None,
                checklist: &[],
                optional: &[],
                subtitle: None,
                extra: None,
                typed: None,
            },
        ),
        channel_admin(
            "channel_archive_confirm",
            AdminStage::Confirm {
                title: "Archive #launch-plan?",
                body: "Nobody can post in it any more. Its messages stay readable and searchable.",
                ok: "Archive",
                danger: true,
                icon: None,
                checklist: &[],
                optional: &[],
                subtitle: None,
                extra: None,
                typed: None,
            },
        ),
        channel_admin(
            "workspace_remove_confirm",
            AdminStage::Confirm {
                title: "Remove Example Workspace from Parla?",
                body: "This signs you out of this workspace on this device only. Nothing is deleted on the server.",
                ok: "Remove workspace",
                danger: true,
                icon: Some(components::icon::IconName::Trash),
                checklist: &[
                    "Its cached messages and files",
                    "2 drafts, 1 scheduled message kept on this device, and queued messages that were not sent",
                    "Its saved sign-in",
                ],
                optional: &[],
                subtitle: None,
                extra: None,
                typed: Some("Example Workspace"),
            },
        ),
        channel_admin(
            "delete_all_confirm",
            AdminStage::Confirm {
                title: "Remove all local data?",
                body: "",
                ok: "Remove and quit",
                danger: true,
                icon: Some(components::icon::IconName::Refresh),
                checklist: &[
                    "3 workspaces and their encrypted stores",
                    "Credentials and store keys",
                    "AI search index",
                    "Plugins and their storage",
                ],
                optional: &["Settings, keymap and your themes"],
                subtitle: Some("Use this before uninstalling, or to start over."),
                extra: Some("Export settings first"),
                typed: None,
            },
        ),
        channel_admin("channel_browser_loading", AdminStage::BrowseLoading),
        channel_admin("channel_browser_filtered", browse_filtered_stage()),
        channel_admin("channel_browser_archived", browse_archived_stage()),
        channel_admin("channel_browser_empty", AdminStage::BrowseEmpty),
        channel_admin(
            "channel_browser_error",
            AdminStage::BrowseError("The channel list could not be loaded."),
        ),
        channel_details_with(
            "channel_details_about_admin",
            components::DetailsTab::About,
            false,
            true,
        ),
        channel_details_with(
            "channel_details_settings_admin",
            components::DetailsTab::Settings,
            false,
            true,
        ),
        channel_details_member_menu(),
        channel_details_member_menu_remove(),
        status_dialog("status_dialog", false),
        status_dialog("status_dialog_custom", true),
        profile_editor(),
        status_presets(),
        dm_scenario("dm_header", true),
        dm_scenario("popout_dm", true),
        dm_scenario("title_menu_dm", true),
        title_menu_channel(),
        dm_scenario("dm_intro", false),
        dm_group_intro(),
        aggregate("all_unreads", components::AggregateKind::Unreads),
        aggregate("all_mentions", components::AggregateKind::Mentions),
        aggregate("all_scheduled", components::AggregateKind::Scheduled),
        all_unreads_previews(),
        all_unreads_later(),
        all_unreads_narrow(),
        all_activity(),
        {
            let mut s = aggregate("all_unreads_confirm", components::AggregateKind::Unreads);
            if let Some(a) = s.aggregate.as_mut() {
                a.confirm = true;
            }
            s
        },
        composer_picker("composer_mention_picker", "Thanks @an"),
        composer_mention_groups(),
        composer_picker("composer_channel_picker", "Moving this to #ge"),
        composer_picker("composer_emoji_picker", "Shipped :partypar"),
        emoji_picker_custom(),
        snippet_card("snippet_card", false),
        snippet_card("snippet_card_expanded", true),
        snippet_card_with("snippet_card_copied", false, true),
        snippet_diff(),
        code_file_card(),
        timeline_attachment_strip(),
        timeline_file_previews(),
        clip_controls(),
        clip_speed_menu(),
        audio_clip(),
        audio_clip_open(),
        audio_clip_menu(),
        video_upload(),
        composer_snippet_offer(),
        composer_snippet_languages(),
        files("files", Vec::new()),
        files_tab("files_tab", true),
        list_view(),
        files_tab("files_tab_empty", false),
        canvas_tab("canvas_tab"),
        files_page("files_page"),
        files(
            "files_upload_progress",
            vec![("design-review.mov".into(), UploadState::Progress(0.4))],
        ),
        files(
            "files_upload_failed",
            vec![("notes.txt".into(), UploadState::Failed)],
        ),
        banner("banner_session_expired", Banner::SessionExpired),
        banner(
            "banner_session_expired_uncached",
            Banner::SessionExpiredUncached,
        ),
        banner("banner_start_failed", Banner::StartFailed),
        banner("banner_session_expiring", Banner::SessionExpiring),
        banner("banner_config_error", Banner::ConfigError),
        banner("banner_incoming_live_call", Banner::IncomingLiveCall),
        toast_stack(),
        plugin_denied_toast(),
        empty_conversation(),
        timeline_loading(),
        timeline_load_error(),
        thread_loading(),
        thread_load_error(),
        dm_section("dm_section_collapsed", false),
        dm_section("dm_section_expanded", true),
        sidebar_pinned_scrolled(),
        long_names(),
        unresolved_names(),
        rail_and_header(),
        rail_self(),
        rail_scroll(),
        rail_multi(),
        split_two(),
        split_opening(),
        split_thread(),
        split_workspaces(),
        split_zoomed(),
        split_drop_target(),
        rail_multi_window(),
        rail_org(),
        notify_controls(),
        notify_menu_extras(),
        notify_menu_sound_open(),
        sidebar_timed_mute(),
        sidebar_starred(),
        search_results(),
        search_pills(),
        search_date_menu(),
        search_recent(),
        search_offline(),
        search_preview(),
        search_sort_menu(),
        search_sorted_oldest(),
        search_more_error(),
    ]
    .into_iter()
    .collect()
}

pub fn by_name(name: &str) -> Option<Scenario> {
    all().into_iter().find(|s| s.name == name)
}

/// The scheduled message's editor with its "Change send time" dialog open.
fn scheduled_edit_time() -> Scenario {
    let mut s = scheduled_view("scheduled_edit_time", false, Some("S1"));
    if let Some(x) = s.scheduled.as_mut() {
        x.picker = true;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_unique_and_snake_case() {
        let all = all();
        assert!(all.len() >= 14, "expected the full library");
        let mut seen = HashSet::new();
        for s in &all {
            assert!(seen.insert(s.name), "duplicate scenario {}", s.name);
            assert!(
                !s.name.is_empty()
                    && s.name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    && !s.name.starts_with('_')
                    && !s.name.ends_with('_'),
                "{} is not snake_case",
                s.name
            );
        }
        for required in ["sign_in", "sidebar_busy", "long_names", "thread_open"] {
            assert!(seen.contains(required), "missing {required}");
        }
    }

    #[test]
    fn by_name_round_trips() {
        for s in all() {
            let again = by_name(s.name).unwrap_or_else(|| panic!("{} not found", s.name));
            assert_eq!(again.name, s.name);
        }
        assert!(by_name("no_such_scenario").is_none());
    }

    #[test]
    fn scenarios_are_self_consistent() {
        for s in all() {
            if let Some(open) = &s.open {
                assert!(!open.0.is_empty(), "{}: empty open id", s.name);
            }
            if let Some(root) = &s.thread {
                assert!(
                    s.open.is_some(),
                    "{}: thread needs an open conversation",
                    s.name
                );
                assert!(!root.0.is_empty());
            }
        }
        assert!(by_name("sign_in").unwrap().sign_in);
        assert!(by_name("thread_open").unwrap().thread.is_some());
        assert!(by_name("composer_editing").unwrap().draft.unwrap().editing);
        assert!(by_name("banner_config_error").unwrap().banner == Some(Banner::ConfigError));
    }

    #[test]
    fn no_fixture_string_names_a_provider() {
        let brand = ["sl", "ack"].concat();
        let src = include_str!("scenario.rs");
        // The source (all fixtures live in it) never names a provider.
        let fixtures = src.split("#[cfg(test)]").next().unwrap().to_lowercase();
        assert!(!fixtures.contains(&brand));
        for s in all() {
            assert!(!format!("{:?}", s.name).to_lowercase().contains(&brand));
        }
    }
}
