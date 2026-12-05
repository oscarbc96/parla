//! Default policies and capabilities (protocol 7.2, 12). The built-in policy
//! is role based; a `PolicyProvider` seam will replace it later.

use parla_protocol::{Policies, caps};

use crate::store::Perms;

/// Capabilities this server implements.
pub fn capabilities() -> Vec<String> {
    [
        caps::THREADS,
        caps::THREAD_INBOX,
        caps::NOTIFY_PREFS,
        caps::EDIT,
        caps::DELETE,
        caps::TYPING,
        caps::OPEN_DIRECT,
        caps::GROUPS,
        caps::MEMBER_LOOKUP,
        caps::STATUS,
        caps::PRESENCE,
        caps::PRESENCE_WATCH,
        caps::DND,
        caps::USER_GROUPS,
        caps::FILES,
        caps::SEARCH,
        caps::PINS,
        caps::BOOKMARKS,
        caps::SAVED,
        caps::SCHEDULED_SEND,
        caps::REMINDERS,
        caps::CUSTOM_EMOJI,
        caps::ADMIN,
        caps::DRAFTS,
        caps::STARS,
        caps::SECTIONS,
        caps::FORWARD,
        caps::PERMALINKS,
        caps::KEYWORDS,
        caps::BOTS,
        caps::COMMANDS,
        caps::EVENT_SUBSCRIPTIONS,
        caps::INTERACTIVE,
        caps::AUTO_REPLIES,
        caps::DOCUMENTS,
        caps::DOCUMENT_OPS,
        "workflows",
        "bot_modals",
        "bot_home",
        "bot_shortcuts",
        "integrations",
        "activity",
        "notification_settings",
        "invite_requests",
        caps::CHANNEL_MANAGERS,
        caps::POSTING_RULES,
        caps::READ_ALL,
        caps::NOTIFY_ANYWAY,
        caps::DND_VIPS,
        caps::PROFILE_FIELD_TYPES,
        caps::USER_GROUP_DEFAULTS,
        caps::REMINDERS_FOR_OTHERS,
        caps::REACTION_USERS,
        caps::PEOPLE_FILTERS,
        caps::NOTIFY_PREFS_SPLIT,
        caps::USER_PREFERENCES,
        caps::FILE_TITLES,
        caps::CHANNEL_BROWSER_OPTIONS,
        caps::NAME_PRONUNCIATION,
        caps::ADMIN_CHANNELS,
        caps::INTERACTIVE_ELEMENTS,
        caps::MODAL_VIEWS,
        caps::WORKFLOW_BRANCHES,
        caps::WORKFLOW_ACTIONS,
        caps::SERVER_LANGUAGES,
        caps::ACCESS_LOGS,
        caps::APP_USER_TOKENS,
        caps::WORKSPACE_DELETION,
        caps::INVITE_RESEND,
        caps::MORE_APP_EVENTS,
        caps::APP_MESSAGE_BLOCKS,
        caps::APP_VIEW_ACTIONS,
        caps::LIST_NOTIFICATIONS,
        caps::WORKFLOW_APP_STEPS,
        caps::NAMED_SCOPES,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// The `policies` object for a user with `role` under the default settings.
/// A workspace's own settings go through `SqliteStorage::policies_of`.
pub fn policies_for(role: &str) -> Policies {
    crate::store::compute_policies(role, &serde_json::Value::Null, None)
}

/// What the storage layer needs to judge an edit or delete by this user.
pub fn perms_for(role: &str) -> Perms {
    let p = policies_for(role);
    Perms {
        edit_window_us: p.edit_window_s.map(|s| s * 1_000_000),
        delete_own: p.delete_own.unwrap_or(true),
        edit_own: true,
        can_edit_any: false,
        can_delete_any: p.can("delete_any"),
        can_broadcast: p.can("use_broadcast"),
        live: None,
    }
}
