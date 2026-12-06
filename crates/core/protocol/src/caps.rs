//! Core capability names, version 1 (§12). A capability containing a dot
//! belongs to an extension.

pub const THREADS: &str = "threads";
pub const THREAD_INBOX: &str = "thread_inbox";
pub const EDIT: &str = "edit";
pub const DELETE: &str = "delete";
pub const TYPING: &str = "typing";
pub const PRESENCE: &str = "presence";
pub const PRESENCE_WATCH: &str = "presence_watch";
pub const OPEN_DIRECT: &str = "open_direct";
pub const MEMBER_LOOKUP: &str = "member_lookup";
pub const USER_GROUPS: &str = "user_groups";
pub const GROUPS: &str = "groups";
pub const SEARCH: &str = "search";
pub const FILES: &str = "files";
pub const CUSTOM_EMOJI: &str = "custom_emoji";
pub const STATUS: &str = "status";
pub const DND: &str = "dnd";
pub const NOTIFY_PREFS: &str = "notify_prefs";
pub const PINS: &str = "pins";
pub const BOOKMARKS: &str = "bookmarks";
pub const SAVED: &str = "saved";
pub const SCHEDULED_SEND: &str = "scheduled_send";
pub const REMINDERS: &str = "reminders";
/// The event socket takes a first frame `{ "type": "auth", "token": ... }`
/// when the upgrade carries no `Authorization` header (browsers, 10).
pub const EVENTS_AUTH_FRAME: &str = "events_auth_frame";
pub const CALLS: &str = "calls";
/// The join answer of a call carries relay transports and limits (8.6.6).
pub const CALLS_RELAY: &str = "calls_relay";
/// Guest links and the guest socket, only with the built-in relay (8.6.7).
pub const CALL_GUESTS: &str = "call_guests";
/// The calls' MLS key distribution (D§6, P§9.5.3).
pub const CALL_E2EE: &str = "call_e2ee";
/// Pointers and remote control in relay calls, sealed packets the relay
/// forwards between members (P§9.5.4); advertised with `call_e2ee`.
pub const CALL_CONTROL: &str = "call_control";
/// Webinars: calls of a channel with a stage and an audience, hands, Q&A and
/// summed reactions (P§9.5.5); advertised with `calls_relay` and `call_e2ee`.
pub const CALL_WEBINARS: &str = "call_webinars";
pub const ADMIN: &str = "admin";
pub const LINK_PREVIEWS: &str = "link_previews";
pub const DRAFTS: &str = "drafts";
pub const STARS: &str = "stars";
pub const SECTIONS: &str = "sections";
pub const FORWARD: &str = "forward";
pub const PERMALINKS: &str = "permalinks";
pub const KEYWORDS: &str = "keywords";
pub const EMAIL_NOTIFICATIONS: &str = "email_notifications";
pub const BOTS: &str = "bots";
pub const COMMANDS: &str = "commands";
pub const EVENT_SUBSCRIPTIONS: &str = "event_subscriptions";
pub const INTERACTIVE: &str = "interactive";
pub const AUTO_REPLIES: &str = "auto_replies";
pub const DOCUMENTS: &str = "documents";
/// Block operations on documents with server-side merging (9.10.1).
pub const DOCUMENT_OPS: &str = "document_ops";
pub const WORKFLOWS: &str = "workflows";
pub const BOT_MODALS: &str = "bot_modals";
pub const BOT_HOME: &str = "bot_home";
pub const BOT_SHORTCUTS: &str = "bot_shortcuts";
pub const ACTIVITY: &str = "activity";
pub const NOTIFICATION_SETTINGS: &str = "notification_settings";
pub const INVITE_REQUESTS: &str = "invite_requests";
pub const PUSH: &str = "push";
pub const INTEGRATIONS: &str = "integrations";
pub const CLIPS: &str = "clips";
pub const SNIPPETS: &str = "snippets";
pub const PUBLIC_LINKS: &str = "public_links";
pub const POLLS: &str = "polls";
pub const LISTS: &str = "lists";
pub const TEMPLATES: &str = "templates";
pub const BOOKMARK_FOLDERS: &str = "bookmark_folders";
pub const ANALYTICS: &str = "analytics";
pub const EMAIL_POSTING: &str = "email_posting";
/// Conversation managers and making a private channel public (8.6).
pub const CHANNEL_MANAGERS: &str = "channel_managers";
/// Posting rules beyond `everyone` and `admins` (8.6).
pub const POSTING_RULES: &str = "posting_rules";
/// `POST /read-all` (8.5).
pub const READ_ALL: &str = "read_all";
/// "Notify anyway" on a direct message (9.1).
pub const NOTIFY_ANYWAY: &str = "notify_anyway";
/// The do-not-disturb VIP list and `allow_notify_anyway` (9.1).
pub const DND_VIPS: &str = "dnd_vips";
/// Typed custom profile fields (9.1).
pub const PROFILE_FIELD_TYPES: &str = "profile_field_types";
/// User group descriptions, default channels and disabling (9.1).
pub const USER_GROUP_DEFAULTS: &str = "user_group_defaults";

/// Text read out of files for file search, and PDF page counts, excerpts and
/// client-supplied preview images (9.2.2, 9.3.2).
pub const FILE_CONTENT_SEARCH: &str = "file_content_search";
/// Reminders for another member or a channel (9.4.1).
pub const REMINDERS_FOR_OTHERS: &str = "reminders_for_others";
/// `GET .../reactions/{emoji}` lists who reacted (8.3).
pub const REACTION_USERS: &str = "reaction_users";
/// Directory search by title, custom fields, group and role (9.1).
pub const PEOPLE_FILTERS: &str = "people_filters";
/// `push_level` and `ignore_channel_mentions` per conversation (9.1).
pub const NOTIFY_PREFS_SPLIT: &str = "notify_prefs_split";
/// Synced user preferences, `/v1/me/preferences` (9.1).
pub const USER_PREFERENCES: &str = "user_preferences";
/// `PATCH /files/{f}` edits the title (9.2).
pub const FILE_TITLES: &str = "file_titles";
/// `archived` and `sort` of the channel browser (8.6).
pub const CHANNEL_BROWSER_OPTIONS: &str = "channel_browser_options";
/// The `pronunciation` profile field (9.1).
pub const NAME_PRONUNCIATION: &str = "name_pronunciation";
/// `GET /admin/conversations`, the admin channel list (9.30).
pub const ADMIN_CHANNELS: &str = "admin_channels";

/// More element kinds in interactive messages and modals (9.9.4, 9.12).
pub const INTERACTIVE_ELEMENTS: &str = "interactive_elements";
/// Modal views: update by id with a hash check, and a stack of at most three (9.12).
pub const MODAL_VIEWS: &str = "modal_views";
/// `if` steps with `then` and `else` arms in workflows (9.11).
pub const WORKFLOW_BRANCHES: &str = "workflow_branches";
/// The steps `reply_in_thread`, `create_channel`, `set_topic`, `add_reaction`
/// and `update_list_row`, and the `channel_created` trigger (9.11).
pub const WORKFLOW_ACTIONS: &str = "workflow_actions";

/// `language` of the own profile and `default_language` of the organisation:
/// the language of the server's pages and mail (6.4a).
pub const SERVER_LANGUAGES: &str = "server_languages";
/// Sign-in records and the integration log (9.62).
pub const ACCESS_LOGS: &str = "access_logs";
/// User-scoped tokens for apps, with a consent page (9.13a).
pub const APP_USER_TOKENS: &str = "app_user_tokens";

/// Deleting a workspace with a grace period, and restoring it (11).
pub const WORKSPACE_DELETION: &str = "workspace_deletion";
/// Resending a pending invite under a new token (9.60.5).
pub const INVITE_RESEND: &str = "invite_resend";
/// The subscription events `user_group_changed`, `conversation_topic_changed`,
/// `user_status_changed` and `conversation_deleted` (9.9.6).
pub const MORE_APP_EVENTS: &str = "more_app_events";
/// Name and icon overrides, `context` and `section` blocks, images by address
/// and webhook posts in a thread (9.9.8).
pub const APP_MESSAGE_BLOCKS: &str = "app_message_blocks";
/// Display blocks and controls in modal views, the `view_action` interaction
/// and options loaded from the bot (9.9.4, 9.12).
pub const APP_VIEW_ACTIONS: &str = "app_view_actions";
/// Activity of lists (`list_assigned`, `list_due`, `list_comment_mention`,
/// `list_row_changed`), following a row, due and done columns, and comments
/// with mentions (9.40.5a).
pub const LIST_NOTIFICATIONS: &str = "list_notifications";
/// Workflow steps supplied by apps, buttons on `send_message` that continue a
/// run and the `list_row_changed` trigger (9.11a).
pub const WORKFLOW_APP_STEPS: &str = "workflow_app_steps";
/// Named, fine-grained scopes for bot tokens and integration clients (§5.3.1).
pub const NAMED_SCOPES: &str = "named_scopes";

/// Every core capability.
pub const ALL: &[&str] = &[
    THREADS,
    THREAD_INBOX,
    EDIT,
    DELETE,
    TYPING,
    PRESENCE,
    PRESENCE_WATCH,
    OPEN_DIRECT,
    MEMBER_LOOKUP,
    USER_GROUPS,
    GROUPS,
    SEARCH,
    FILES,
    CUSTOM_EMOJI,
    STATUS,
    DND,
    NOTIFY_PREFS,
    PINS,
    BOOKMARKS,
    SAVED,
    SCHEDULED_SEND,
    REMINDERS,
    CALLS,
    CALLS_RELAY,
    CALL_GUESTS,
    CALL_E2EE,
    CALL_CONTROL,
    CALL_WEBINARS,
    ADMIN,
    LINK_PREVIEWS,
    DRAFTS,
    STARS,
    SECTIONS,
    FORWARD,
    PERMALINKS,
    KEYWORDS,
    EMAIL_NOTIFICATIONS,
    BOTS,
    COMMANDS,
    EVENT_SUBSCRIPTIONS,
    INTERACTIVE,
    AUTO_REPLIES,
    DOCUMENTS,
    DOCUMENT_OPS,
    WORKFLOWS,
    BOT_MODALS,
    BOT_HOME,
    BOT_SHORTCUTS,
    ACTIVITY,
    NOTIFICATION_SETTINGS,
    INVITE_REQUESTS,
    PUSH,
    INTEGRATIONS,
    CLIPS,
    SNIPPETS,
    PUBLIC_LINKS,
    POLLS,
    LISTS,
    TEMPLATES,
    BOOKMARK_FOLDERS,
    ANALYTICS,
    EMAIL_POSTING,
    FILE_CONTENT_SEARCH,
    CHANNEL_MANAGERS,
    POSTING_RULES,
    READ_ALL,
    NOTIFY_ANYWAY,
    DND_VIPS,
    PROFILE_FIELD_TYPES,
    USER_GROUP_DEFAULTS,
    REMINDERS_FOR_OTHERS,
    REACTION_USERS,
    PEOPLE_FILTERS,
    NOTIFY_PREFS_SPLIT,
    USER_PREFERENCES,
    FILE_TITLES,
    CHANNEL_BROWSER_OPTIONS,
    NAME_PRONUNCIATION,
    ADMIN_CHANNELS,
    INTERACTIVE_ELEMENTS,
    MODAL_VIEWS,
    WORKFLOW_BRANCHES,
    WORKFLOW_ACTIONS,
    SERVER_LANGUAGES,
    ACCESS_LOGS,
    APP_USER_TOKENS,
    WORKSPACE_DELETION,
    INVITE_RESEND,
    MORE_APP_EVENTS,
    APP_MESSAGE_BLOCKS,
    APP_VIEW_ACTIONS,
    LIST_NOTIFICATIONS,
    WORKFLOW_APP_STEPS,
    NAMED_SCOPES,
    EVENTS_AUTH_FRAME,
];
