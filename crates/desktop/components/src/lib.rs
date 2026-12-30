//! Provider-neutral UI components for Parla.

// The catalog is embedded from `i18n/*.ftl`; `t!` is defined here for every module.
i18n::namespace!("components");

pub mod a11y;
pub mod aggregate_views;
pub mod ai_problem;
pub(crate) mod app_controls;
pub mod app_form;
pub mod ask;
pub mod attachment_strip;
pub mod audit_log;
pub mod badge;
pub mod badge_motion;
pub mod bookmarks_bar;
mod broadcast_context;
pub mod call_bar;
pub mod call_card;
pub mod call_mini;
mod call_motion;
pub mod call_pill;
pub mod canvas_view;
pub mod caret;
pub mod caret_bar;
pub mod catch_up;
pub mod catch_up_all;
pub mod channel_admin;
pub mod channel_details;
pub mod chart;
pub mod chip;
pub mod clip;
pub mod clip_recorder;
pub mod code_block_header;
pub mod code_viewer;
pub mod command_palette;
pub mod completion;
pub mod composer;
pub mod confirm_write;
pub mod controls;
pub mod conversation_menu;
pub mod copy_feedback;
pub mod datetime_picker;
pub mod density;
pub mod dialog;
pub mod diff_rows;
pub mod dnd_menu;
pub mod drafts_view;
pub mod emoji_picker;
pub mod external;
pub mod external_editor;
pub mod files;
pub mod files_page;
pub mod files_tab;
pub mod format_toolbar;
pub mod forward_dialog;
pub mod gif_picker;
mod give_way;
pub mod group_panel;
pub mod header;
pub mod icon;
pub mod index_progress;
pub mod keycap;
pub(crate) mod keys;
mod link_menu;
pub mod links;
pub mod list_view;
pub mod live_call_bar;
pub mod live_format;
pub mod live_settings;
pub mod load_state;
pub mod logo;
pub mod media_viewer;
pub mod menu_toggle;
pub mod month_picker;
pub mod motion;
pub mod pane_ground;
pub use app_form::{AppFormChoices, AppFormDialog, AppFormEvent};
pub mod message_actions;
mod message_files;
pub mod message_row;
pub mod nav_stack;
pub mod notify_menu;
pub mod onboarding;
pub mod open_window;
pub mod pane_workspace;
pub mod people_directory;
pub mod picker;
pub mod pins_popover;
pub mod platform;
pub mod plugin_header;
pub mod plugin_images;
pub mod plugin_install;
pub mod plugin_panel;
pub mod plugin_slash;
pub mod plugin_view;
pub mod plugin_web;
pub mod popover;
pub mod presend;
pub mod profile_editor;
pub mod profile_panel;
pub(crate) mod pump;
pub mod quick_switcher;
pub mod rail;
mod reaction_motion;
pub mod reactions;
pub mod region_overlay;
pub mod reminders_view;
pub mod render_cache;
pub mod resize_handle;
pub mod rich_text;
pub mod ring_banner;
pub mod saved_view;
pub mod scheduled_view;
pub(crate) mod search_field;
pub mod search_panel;
mod search_pills;
pub mod send_later;
pub mod settings_controls;
pub mod share_picker;
pub mod shortcuts_sheet;
pub mod sidebar;
pub mod sidebar_handle;
pub mod sidebar_resize;
pub mod sidebar_sections;
pub mod sign_in;
pub mod slash_menu;
pub mod snippet;
pub mod snippet_highlight;
pub mod spinner;
pub mod status_dialog;
pub mod status_mark;
pub mod submenu;
pub mod text_input;
pub mod text_selection;
pub mod thread_panel;
pub mod thread_summary;
pub mod threads_view;
pub mod timeline;
pub mod timeline_dividers;
pub mod timeline_motion;
pub use timeline_motion::RowPart;
pub mod toast_stack;
pub mod tour;
pub mod tree_filter;
pub mod truncate;
pub mod typing_dots;
pub mod upload;
pub mod video_stage;
pub mod vtt;
pub mod webinar_panel;
pub mod workspace_picker;

pub use aggregate_views::{
    ActivityCard, ActivityRow, ActivityTab, AggregateEntry, AggregateEvent, AggregateKind,
    AggregateSource, AggregateTarget, AggregateView, AllMentions, AllScheduled, AllUnreads,
    LaterGroup, LaterItem, LaterRow, MentionItem, MentionLine, PAGE, PREVIEW_FOLD, ScheduledItem,
    UnreadItem, WorkspaceTag, activity_card, later_aside_fits, later_groups, mention_spans,
};
pub use audit_log::{AuditError, AuditLogView, AuditNames, ClearAuditLog};
pub use badge::{workspace_badge, workspace_badge_sized};
pub use bookmarks_bar::{BookmarksBar, Chip};
pub use call_bar::{
    CallAvatar, CallBar, CallBarEvent, CallBarLayout, CallBarModel, CallBarPhase, CallBarWebinar,
    CallPending, CallPerson, CallRoleNote, CallShortcut, CallShortcutKind, DeviceMenu,
    DeviceMenuView, DevicePanel, DeviceRow, GuestLinkControl, GuestLinkNote, MediaState,
    MuteControl, VideoButton, VideoButtons, VideoControl, VideoControls, VideoSide,
    call_bar_layout, call_pending_room, call_reaction_glyph, call_title, call_title_strip,
    elapsed_label, guest_link_failure_color, pending_label, pending_people,
};
pub use call_card::{CallAction, CallNode, LiveCallHere, call_node};
pub use call_mini::{
    CallMini, CallMiniLayout, MiniFace, call_window_people, call_window_people_label,
    call_window_tools, call_window_wide,
};
pub use call_pill::{
    CALL_PILL_PLACE, CallPill, CallPillEvent, CallPillPlace, header_call_pill, set_header_call_pill,
};
pub use canvas_view::{
    CanvasDone, CanvasError, CanvasIdDone, CanvasLoad, CanvasSource, CanvasView,
};
pub use channel_admin::{
    BROWSE_DEBOUNCE, BrowseFilter, BrowseRow, BrowseRowText, BrowseSort, ChannelBrowser,
    ChannelBrowserEvent, ChecklistRow, ConfirmDialog, ConfirmEvent, CreateChannelDialog,
    CreateChannelEvent, DeletePreview, EditChannelDialog, EditChannelEvent, EditField,
    InviteDialog, InviteEvent, InviteRow, NameCheck,
};
pub use channel_details::{
    ChannelDetailsEvent, ChannelDetailsPanel, ChannelDetailsSource, DetailsAbout, DetailsTab,
    MemberList, MemberRow, conversation_people, filter_members, member_rows, recent_people,
};
pub use command_palette::{
    CommandDelegate, CommandItem, CommandPalette, is_palette_action, palette_action_names,
};
pub use completion::{Completion, CompletionKind};
pub use composer::{
    Cancel, Composer, ComposerEvent, ComposerSource, EditLast, NewSnippet, Newline, OpenInEditor,
    Send, ToggleBroadcast, UnsavedDraft,
};
pub use confirm_write::{
    ApproveWrite, ApproveWriteForSession, ConfirmWriteEvent, ConfirmWriteView, DeclineWrite,
};
pub use conversation_menu::{level_label, level_mark};
pub use datetime_picker::{CustomCheck, check_custom};
pub use dnd_menu::{
    PauseChoice, PauseRow, minutes_until_tomorrow, parse_custom_minutes, pause_rows,
};
pub use drafts_view::{DraftItem, DraftKind, DraftRow, DraftsEvent, DraftsSource, DraftsView};
pub use emoji_picker::{
    Confirm as PickerConfirm, Dismiss as PickerDismiss, EmojiPicked, EmojiPicker, PickerCategory,
    PickerDismissed, PickerTab, SelectLeft, SelectRight, fuzzy_score,
};
pub use files::{FileNotice, StagedFile, StagedSnippet, StagedState, toast_saved};
pub use files_page::{FilesPage, FilesPageEvent};
pub use files_tab::{
    FileOpen, FilesDone, FilesLoad, FilesScope, FilesSource, FilesTab, FilesTabEvent,
};
pub use forward_dialog::{
    FORWARD_ROWS_MAX, ForwardDialog, ForwardEvent, ForwardQuote, forward_quote,
};
pub use group_panel::{
    GroupBody, GroupMemberRow, GroupModel, GroupPanel, GroupPanelEvent, GroupSource, group_model,
};
pub use header::{
    ConversationTab, HeaderAction, HeaderActions, HeaderDropped, HeaderInfo, HeaderTitlebar,
    NotifyMenuFn, PinsFn, TabFn, ToggleFn, conversation_header, dm_presence, header_dropped,
    header_info, menu_anchor,
};
pub use icon::{Icon, IconName};
pub use link_menu::{LinkMenu, LinkPress, OnLinkMenu};
pub use links::{LinkAction, open_link};
pub use list_view::{ListDone, ListError, ListLoad, ListSource, ListView};
pub use live_call_bar::{BarView, LiveCallAction, LiveCallBar, LiveCallSource, live_call_action};
pub use message_actions::{MessageAction, actions_for};
pub use message_row::{
    AuthorLink, GROUP_WINDOW_SECS, MessageRow, PREVIEW_CHARS, PreviewLine, author_name,
    format_date_time, format_time, group_flags, headerless, preview_line, preview_text, row_name,
    user_name,
};
pub use notify_menu::{
    ExtraAction as ExtraActionFn, MenuExtra, MenuKind, NotifyControls, NotifyMenu, RADIO_LEVELS,
    default_level as notify_default_level, display_binding, paused_text,
};
pub use people_directory::{
    CARDS_PER_ROW, GroupEntry, MAX_GROUP_ROWS, PeopleDirectory, PeopleEvent, PeopleFilter,
    PeopleFilters, PeopleIndex, PeopleSource, PersonEntry,
};
pub use picker::{MAX_ROWS, PasteOutcome, Picker, PickerDelegate, PickerEvent};
pub use pins_popover::PinsPopover;
pub use plugin_panel::{PluginPanel, PluginPanelEvent};
pub use plugin_view::{OnViewEvent, ViewUi, render_tree};
pub use profile_editor::{EditorField, ProfileEditor, ProfileEditorEvent};
pub use profile_panel::{
    PictureView, ProfileModel, ProfilePanel, ProfilePanelEvent, ProfileSource, local_time_line,
    next_presence, picture_menu_remove_color, profile_model, zone_place,
};
pub use quick_switcher::{
    Destination, GoBack, GoForward, QuickSwitch, QuickSwitcher, RecentKey, SwitchDelegate,
    SwitchGroup, SwitchItem, SwitchKind, SwitchScope, SwitchTarget, destination_item,
    label_highlights, person_context, person_item, person_keywords, rank,
};
pub use reactions::{
    MAX_TOOLTIP_NAMES, Pill, glyph, pill_image, pill_label, tooltip_text, tooltip_view,
};
pub use region_overlay::{
    ArrowDir, Handle, MIN_REGION_POINTS, RegionCursor, RegionInput, RegionOutcome, RegionOverlay,
    RegionOverlayEvent, RegionSelection,
};
pub use reminders_view::{
    ReminderGroups, ReminderRow, RemindersEvent, RemindersSource, RemindersView, preset_label,
};
pub use render_cache::RenderCache;
pub use rich_text::{
    ActionsContext, CodeHighlights, ControlAction, ControlPress, ImageHook, Node, OnControl,
    OpenConversation, OpenGroup, OpenUrl, OpenUser, RichColors, RichTextCx, Role, Span, TextNode,
    actions_context, break_long_tokens, build_nodes, code_block, code_block_builds,
    render_rich_text, role_highlight,
};
#[cfg(feature = "test-support")]
pub use ring_banner::ring_pulse_renders;
pub use ring_banner::{RingBannerData, ring_banner};
pub use saved_view::{
    CollectionEvent, CollectionsSource, DueChoice, DueRow, Preview, PreviewCache, SavedRow,
    SavedView, preview,
};
pub use scheduled_view::{
    DayGroup, ScheduledEvent, ScheduledFilter, ScheduledRow, ScheduledSource, ScheduledView,
};
pub use search_panel::{
    CONTEXT_AROUND, FilterChoice, Search, SearchPanel, SearchPanelEvent, SearchResults, SearchRow,
    SearchScope, SearchSource, SearchTarget, context_around, filter_values, highlight_spans,
    merge_people_rows, people_rows, query_filter, resolve_user_ids, results_count_label,
    results_label, search_context_width, toggle_value, without_filter, workspace_choices,
};
pub use send_later::{SendChoice, SendLaterConfig, SendLaterRow, needs_local, preset_choices};
pub use share_picker::{
    ShareChoice, ShareDisplay, ShareList, SharePickerEvent, SharePickerModel, ShareRect,
    ShareSource, ShareTab, ShareThumbnail, ShareWindow, share_picker, share_pill,
    share_pill_region, system_share_name,
};
pub use sidebar::{
    DraggedRow, DraggedSection, MemberIndex, NextConversation, NextUnread, Open, PrevConversation,
    PrevUnread, SelectNext, SelectPrev, Sidebar, SidebarEvent, SidebarOption, SidebarRow,
    SidebarSection, SidebarSource, SidebarView, adjacent_conversation, best_name, build_rows,
    build_rows_indexed, build_rows_pinned, build_rows_sections, build_rows_with,
    conversation_label, header_chevron, next_unread, prev_unread,
};
pub use sidebar_sections::{
    ChangeContext, DirtyPush, RemoteCall, SECTION_NAME_MAX, SectionApplied, SectionJob,
    SectionMerge, SectionOp, SectionPush, apply_section_change_flagged, apply_section_change_with,
    apply_section_op, apply_section_op_with, deleted_remote, mark_dirty,
    merge_remote_sections_from, merge_remote_sections_with, next_section_id, resolve_job,
    section_jobs, section_of,
};
pub use spinner::Spinner;
pub use status_dialog::{
    ExpiryChoice, ExpiryRow, StatusDialog, StatusDialogEvent, StatusPreset, expiry_at, expiry_rows,
    status_presets,
};
pub use thread_panel::{ClosePanel, ThreadPanel, ThreadPanelEvent, ThreadSource};
pub use thread_summary::{ThreadSummary, relative_time};
pub use threads_view::{ThreadRow, ThreadsView};
pub use timeline::{
    AddReaction, ChannelIntroAction, ChannelIntroActions, CopyLink, DeleteMessage, EditMessage,
    LinkPreview, LinkPreviewState, MarkUnread, OpenActions, OpenThread, Timeline, TimelineEvent,
    TimelineSource, TogglePin, ToggleSaved,
};
pub use toast_stack::{
    MAX_QUEUED_TOASTS, MAX_VISIBLE_TOASTS, Shown, TOAST_ACTION_MIN, TOAST_ERROR_TIMEOUT,
    TOAST_TIMEOUT, Toast, ToastId, ToastKind, ToastStack, Toasts,
};
pub use truncate::{Ellipsize, truncated_label};
pub use typing_dots::TypingDots;
pub use video_stage::{
    LayoutToggle, LivePicture, MAX_STRIP_TILES, MAX_VIDEO_TILES, OnLayoutToggle, ScreenFit,
    ScreenViewer, ScreenViewerEvent, StageLayout, VideoGrid, VideoPicture, VideoStageContent,
    VideoStageLayout, VideoStageModel, VideoStrip, VideoTileContent, VideoTileModel, frame_image,
    video_grid, video_stage, video_stage_full, video_stage_with, video_strip,
};

pub use media::{Motion, NowGlobal, motion, now, now_secs, set_motion, set_now};

/// The time zone UI code formats times in. Defaults to the system zone; visual
/// tests install a fixed one so baselines do not depend on the machine.
pub struct TimeZoneGlobal(pub jiff::tz::TimeZone);

impl gpui::Global for TimeZoneGlobal {}

/// The installed time zone, or the system's.
pub fn time_zone(cx: &gpui::App) -> jiff::tz::TimeZone {
    cx.try_global::<TimeZoneGlobal>()
        .map_or_else(jiff::tz::TimeZone::system, |g| g.0.clone())
}

/// Installs a time zone.
pub fn set_time_zone(cx: &mut gpui::App, tz: jiff::tz::TimeZone) {
    cx.set_global(TimeZoneGlobal(tz));
}

/// The components catalog, for the app's `i18n::gpui::init`.
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}

/// The bindings focused controls need whatever the keymap says: call it again
/// after clearing and rebinding the key bindings.
pub fn bind_focus_keys(cx: &mut gpui::App) {
    composer::bind_focus_keys(cx);
    text_input::bind_focus_keys(cx);
}

/// Registers the default key bindings of every component. Also installs a
/// source-language localizer when the host has not set one up (tests, tools);
/// the app installs its own, with the user's language, before calling this.
pub fn init(cx: &mut gpui::App) {
    if !cx.has_global::<i18n::gpui::I18n>() {
        let source = i18n::LocaleSet::embedded().source.clone();
        i18n::gpui::init(cx, &[catalog()], i18n::LocalePref::Code(source));
    }
    // GPUI Base primitives (popover, dialog, focus trap) and the theme they
    // read. The mapping is refreshed by every `themes::apply`.
    gpui_base::init(cx);
    themes::base_theme::install(cx);
    composer::init(cx);
    text_input::init(cx);
    emoji_picker::init(cx);
    gif_picker::init(cx);
    confirm_write::init(cx);
    sidebar::init(cx);
}
pub use webinar_panel::{
    AttendeeLoad, AttendeePanel, AttendeePanelEvent, AttendeePanelModel, WebinarPerson,
};
