//! Scopes of bot tokens, integration clients and personal access tokens
//! (protocol 5.3 and 9.9.0): the named scopes and the one table that says
//! which scope each route needs.
//!
//! A token carries named scopes only (`history_read`, `chat_write`, ...);
//! `admin` covers every scope.

use axum::http::Method;

pub use protocol::scopes::{NAMED, READ_SET, expand, expand_str, is_read_only, known};

/// What a request needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// This named scope (or `admin`).
    Scope(&'static str),
    /// Any token: the caller's own identity and own state.
    Free,
    /// The `admin` scope: administration and the account security calls.
    Admin,
    /// No token at all (pages, webhooks by secret, probes).
    Public,
    /// The route has no such method.
    NoSuch,
}

impl Need {
    /// The scope to name in a refusal.
    pub fn name(self) -> &'static str {
        match self {
            Need::Scope(s) => s,
            _ => "admin",
        }
    }
}

fn need_of(s: &'static str) -> Need {
    match s {
        "-" => Need::NoSuch,
        "free" => Need::Free,
        "admin" => Need::Admin,
        "public" => Need::Public,
        other => Need::Scope(other),
    }
}

/// The route table: path pattern, the scope for reads (`GET`), the scope for
/// anything else. `w/` stands for `workspaces/{w}/`; `{x}` matches one segment;
/// a literal segment wins over a `{x}`. Every route of the server is here; a
/// test fails for one that is not.
pub const TABLE: &[(&str, &str, &str)] = &[
    // ---- public: never reach the token check
    (".well-known/parla", "public", "-"),
    // The media socket: the single-use ticket is the credential.
    ("v1/media/{call}", "public", "-"),
    // The call guest join page and its assets (spec 8.6.7): no account; the
    // page holds nothing until a guest enters with the link's code.
    ("call/{code}", "public", "-"),
    ("app", "public", "-"),
    ("app/callback", "public", "-"),
    ("app/assets/{file}", "public", "-"),
    ("call/assets/{file}", "public", "-"),
    ("mic_encoder_worklet.js", "public", "-"),
    ("mic_encoder_bg.wasm", "public", "-"),
    (".well-known/oauth-authorization-server", "public", "-"),
    ("oauth/token", "-", "public"),
    ("oauth/revoke", "-", "public"),
    ("oauth/authorize", "public", "-"),
    ("oauth/continue", "public", "public"),
    ("signin", "-", "public"),
    ("signin/code", "-", "public"),
    ("signin/email", "-", "public"),
    ("signin/with/{m}", "-", "public"),
    ("setup", "public", "public"),
    ("invite/{t}", "public", "public"),
    ("reset", "public", "public"),
    ("reset/{t}", "public", "public"),
    ("signup", "public", "public"),
    ("static/passkey.js", "public", "-"),
    ("webauthn/register/options", "-", "public"),
    ("webauthn/register", "-", "public"),
    ("webauthn/options", "-", "public"),
    ("webauthn/assert", "-", "public"),
    ("security/passkeys", "public", "-"),
    ("security/passkeys/rename", "-", "public"),
    ("security/passkeys/delete", "-", "public"),
    ("public/files/{t}", "public", "-"),
    ("public/files", "public", "-"),
    ("m/{u}", "public", "-"),
    ("d/{u}", "public", "-"),
    ("l/{u}", "public", "-"),
    ("v1/unsubscribe/{t}", "public", "public"),
    ("v1/exports/download/{s}", "public", "-"),
    ("v1/hooks/{id}", "-", "public"),
    ("v1/hooks/{id}/{s}", "-", "public"),
    ("v1/workflow-hooks/{s}", "-", "public"),
    ("v1/workflow-hooks", "-", "public"),
    ("v1/inbound/mail", "-", "public"),
    ("v1/call-guests/socket", "public", "-"),
    ("v1/call-guests/{code}", "-", "public"),
    ("healthz", "public", "-"),
    ("readyz", "public", "-"),
    ("metrics", "public", "-"),
    // ---- the caller's own identity and state: any token
    ("v1/session", "free", "-"),
    ("v1/me/profile", "-", "profile_write"),
    ("v1/me/status", "-", "profile_write"),
    ("v1/me/presence", "-", "profile_write"),
    ("v1/me/dnd", "dnd_read", "profile_write"),
    ("v1/me/preferences", "free", "profile_write"),
    ("v1/permalinks/{u}", "history_read", "-"),
    ("w/activity", "history_read", "-"),
    ("w/activity/read", "-", "chat_write"),
    ("w/read-all", "-", "chat_write"),
    ("w/drafts", "free", "-"),
    ("w/conversations/{c}/draft", "free", "chat_write"),
    ("w/conversations/{c}/star", "-", "chat_write"),
    ("w/conversations/{c}/prefs", "-", "chat_write"),
    ("w/sections", "free", "chat_write"),
    ("w/sections/order", "-", "chat_write"),
    ("w/sections/{id}", "-", "chat_write"),
    ("w/prefs/sidebar", "-", "chat_write"),
    ("w/prefs/keywords", "-", "chat_write"),
    ("w/prefs/email", "-", "chat_write"),
    ("w/saved", "history_read", "-"),
    ("w/saved/{c}/{ts}", "-", "chat_write"),
    // ---- account security and administration
    ("v1/me/sign-ins", "free", "-"),
    ("v1/me/notification-settings", "free", "profile_write"),
    ("v1/me/email", "-", "profile_write"),
    ("v1/me/email/confirm", "-", "profile_write"),
    ("v1/me/deactivate", "-", "profile_write"),
    ("v1/invites/accept", "-", "profile_write"),
    ("v1/devices", "free", "-"),
    ("v1/devices/current/call-identity", "-", "profile_write"),
    ("v1/devices/{id}", "-", "profile_write"),
    ("v1/me/sessions", "free", "profile_write"),
    ("v1/me/sessions/{id}", "-", "profile_write"),
    ("v1/me/password", "-", "profile_write"),
    ("v1/me/totp", "free", "profile_write"),
    ("v1/me/totp/confirm", "-", "profile_write"),
    ("v1/me/passkeys", "free", "profile_write"),
    ("v1/me/passkeys/options", "-", "profile_write"),
    ("v1/me/passkeys/{id}", "-", "profile_write"),
    ("v1/me/passkeys/link", "-", "profile_write"),
    ("v1/me/reauth", "-", "profile_write"),
    ("v1/me/tokens", "free", "profile_write"),
    ("v1/me/tokens/{id}", "-", "profile_write"),
    ("v1/me/push-devices", "free", "profile_write"),
    ("v1/me/push-devices/{id}", "-", "profile_write"),
    ("v1/me/export", "-", "profile_write"),
    ("v1/me/exports", "free", "-"),
    ("v1/me/exports/{id}", "free", "-"),
    ("v1/me/exports/{id}/link", "-", "profile_write"),
    ("v1/me/app-grants", "free", "-"),
    ("v1/me/app-grants/{id}", "-", "profile_write"),
    ("v1/admin/accounts", "admin", "-"),
    ("v1/admin/accounts/{u}/sign-out", "-", "admin"),
    ("v1/admin/accounts/{u}/deactivate", "-", "admin"),
    ("v1/admin/accounts/{u}/reactivate", "-", "admin"),
    ("v1/admin/accounts/{u}/reset-second-factor", "-", "admin"),
    ("v1/admin/workspaces", "admin", "admin"),
    ("v1/admin/workspaces/{w}", "-", "admin"),
    ("v1/admin/workspaces/{w}/restore", "-", "admin"),
    ("v1/admin/org", "admin", "admin"),
    ("v1/admin/invites/{id}/resend", "-", "admin"),
    ("v1/admin/exports", "admin", "admin"),
    ("v1/admin/exports/{id}", "admin", "-"),
    ("v1/admin/exports/{id}/link", "-", "admin"),
    ("w/admin/members", "admin", "-"),
    ("w/admin/members.csv", "admin", "-"),
    ("w/admin/members/{u}", "-", "admin"),
    ("w/admin/members/{u}/sign-out", "-", "admin"),
    ("w/admin/members/{u}/force-password-reset", "-", "admin"),
    ("w/admin/members/{u}/reset-second-factor", "-", "admin"),
    ("w/admin/transfer-ownership", "-", "admin"),
    ("w/admin/overview", "admin", "-"),
    ("w/admin/conversations", "admin", "-"),
    ("w/admin/invites", "admin", "admin"),
    ("w/admin/invites/{id}", "-", "admin"),
    ("w/admin/analytics", "admin", "-"),
    ("w/admin/link-previews", "admin", "admin"),
    ("w/leave", "-", "chat_write"),
    ("w/settings", "channels_read", "admin"),
    ("w/exports", "admin", "admin"),
    ("w/exports/{id}", "admin", "-"),
    ("w/export-schedules", "admin", "admin"),
    ("w/export-schedules/{id}", "-", "admin"),
    ("w/exports/{id}/link", "-", "admin"),
    ("w/integration-log", "admin", "-"),
    ("w/members/{u}/sign-ins", "users_read", "-"),
    ("w/app-grants", "admin", "-"),
    ("w/app-grants/{id}", "-", "admin"),
    ("w/integrations", "admin", "-"),
    ("w/integrations/{id}", "-", "admin"),
    ("w/integrations/clients", "admin", "admin"),
    ("w/integrations/clients/{id}", "-", "admin"),
    ("w/integrations/clients/{id}/rotate", "-", "admin"),
    ("w/integrations/clients/{id}/approval", "-", "admin"),
    ("w/integrations/requests", "admin", "admin"),
    ("w/integrations/requests/{id}/approve", "-", "admin"),
    ("w/integrations/requests/{id}/deny", "-", "admin"),
    ("w/invite-requests", "free", "chat_write"),
    ("w/invite-requests/{id}/approve", "-", "admin"),
    ("w/invite-requests/{id}/deny", "-", "admin"),
    ("w/groups", "channels_read", "admin"),
    ("w/groups/{g}", "-", "admin"),
    ("w/webhooks", "channels_read", "admin"),
    ("w/webhooks/{id}", "-", "admin"),
    ("w/webhooks/{id}/rotate", "-", "admin"),
    ("w/bots", "users_read", "chat_write"),
    ("w/bots/{id}", "users_read", "chat_write"),
    ("w/bots/{id}/takeover", "-", "admin"),
    ("w/bots/{id}/tokens", "users_read", "chat_write"),
    ("w/bots/{id}/tokens/{tid}", "-", "chat_write"),
    ("w/bots/{id}/tokens/{tid}/rotate", "-", "chat_write"),
    ("w/link-domains", "admin", "-"),
    ("w/bots/{id}/link-domains", "users_read", "chat_write"),
    ("w/bots/{id}/link-domains/{d}/approve", "-", "admin"),
    ("w/email-addresses", "channels_read", "channels_manage"),
    ("w/email-addresses/{id}", "-", "channels_manage"),
    // ---- conversations and messages
    ("w/events", "history_read", "-"),
    ("w/bootstrap", "channels_read", "-"),
    ("w/conversations", "channels_read", "channels_manage"),
    ("w/conversations/direct", "-", "channels_manage"),
    ("w/conversations/{c}", "channels_read", "channels_manage"),
    ("w/conversations/{c}/join", "-", "channels_manage"),
    ("w/conversations/{c}/leave", "-", "channels_manage"),
    (
        "w/conversations/{c}/members",
        "channels_read",
        "channels_manage",
    ),
    ("w/conversations/{c}/members/{u}", "-", "channels_manage"),
    ("w/conversations/{c}/messages", "history_read", "chat_write"),
    (
        "w/conversations/{c}/messages/{ts}",
        "history_read",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/seen",
        "history_read",
        "-",
    ),
    (
        "w/conversations/{c}/messages/{ts}/notify-anyway",
        "-",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/unfurl",
        "-",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/previews",
        "-",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/images/{n}",
        "files_read",
        "-",
    ),
    (
        "w/conversations/{c}/messages/{ts}/actions/{a}",
        "-",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/options",
        "-",
        "chat_write",
    ),
    (
        "w/conversations/{c}/messages/{ts}/reactions/{e}",
        "reactions_read",
        "reactions_write",
    ),
    ("w/conversations/{c}/read", "-", "chat_write"),
    ("w/conversations/{c}/typing", "-", "chat_write"),
    ("w/conversations/{c}/threads/{r}", "history_read", "-"),
    ("w/conversations/{c}/threads/{r}/follow", "-", "chat_write"),
    ("w/conversations/{c}/threads/{r}/read", "-", "chat_write"),
    ("w/conversations/{c}/ephemeral", "-", "commands"),
    ("w/conversations/{c}/pins", "pins_read", "-"),
    ("w/conversations/{c}/pins/{ts}", "-", "pins_write"),
    (
        "w/conversations/{c}/bookmarks",
        "channels_read",
        "channels_manage",
    ),
    ("w/conversations/{c}/bookmarks/{id}", "-", "channels_manage"),
    (
        "w/conversations/{c}/bookmark-folders",
        "channels_read",
        "channels_manage",
    ),
    (
        "w/conversations/{c}/bookmark-folders/{id}",
        "-",
        "channels_manage",
    ),
    ("w/conversations/{c}/polls", "-", "chat_write"),
    ("w/conversations/{c}/polls/{ts}/vote", "-", "chat_write"),
    ("w/conversations/{c}/polls/{ts}/close", "-", "chat_write"),
    ("w/conversations/{c}/calls", "-", "chat_write"),
    ("w/calls", "channels_read", "-"),
    ("w/calls/{id}", "channels_read", "-"),
    ("w/calls/{id}/join", "-", "chat_write"),
    ("w/calls/{id}/invite", "-", "chat_write"),
    ("w/calls/{id}/leave", "-", "chat_write"),
    ("w/calls/{id}/decline", "-", "chat_write"),
    ("w/calls/{id}/state", "-", "chat_write"),
    ("w/calls/{id}/reactions", "-", "chat_write"),
    ("w/calls/{id}/e2ee/group", "-", "chat_write"),
    ("w/calls/{id}/e2ee/key-packages", "-", "chat_write"),
    ("w/calls/{id}/e2ee/commits", "channels_read", "chat_write"),
    ("w/calls/{id}/participants/{user}", "-", "chat_write"),
    ("w/calls/{id}/roles/{user}", "-", "chat_write"),
    ("w/calls/{id}/attendees", "channels_read", "-"),
    ("w/calls/{id}/questions", "channels_read", "chat_write"),
    ("w/calls/{id}/questions/{q}", "-", "chat_write"),
    ("w/calls/{id}/questions/{q}/vote", "-", "chat_write"),
    ("w/calls/{id}/guest-links", "channels_read", "chat_write"),
    ("w/calls/{id}/guest-links/{link}", "-", "chat_write"),
    ("w/calls/{id}/guests/{g}/admit", "-", "chat_write"),
    ("w/calls/{id}/guests/{g}/deny", "-", "chat_write"),
    ("w/calls/{id}/guests/{g}", "-", "chat_write"),
    ("w/calls/{id}/notes", "history_read", "-"),
    ("w/threads", "history_read", "-"),
    ("w/counts", "channels_read", "-"),
    ("w/search/messages", "history_read", "-"),
    ("w/search/files", "files_read", "-"),
    ("w/search/conversations", "channels_read", "-"),
    ("w/search/documents", "files_read", "-"),
    ("w/search/lists", "lists_read", "-"),
    ("w/templates", "history_read", "chat_write"),
    ("w/templates/{id}", "history_read", "chat_write"),
    ("w/scheduled", "history_read", "chat_write"),
    ("w/scheduled/{id}", "-", "chat_write"),
    ("w/scheduled/{id}/send", "-", "chat_write"),
    ("w/reminders", "history_read", "reminders_write"),
    ("w/reminders/{id}", "-", "reminders_write"),
    ("w/reminders/{id}/complete", "-", "reminders_write"),
    ("w/reminders/{id}/snooze", "-", "reminders_write"),
    ("w/auto-replies", "channels_read", "admin"),
    ("w/auto-replies/{id}", "-", "admin"),
    // ---- people
    ("w/members", "users_read", "-"),
    ("w/members/{u}/profile", "users_read", "-"),
    ("w/dnd", "dnd_read", "-"),
    ("w/user-groups", "usergroups_read", "usergroups_write"),
    ("w/user-groups/{id}", "usergroups_read", "usergroups_write"),
    ("w/user-groups/{id}/members", "-", "usergroups_write"),
    ("w/user-groups/{id}/members/{u}", "-", "usergroups_write"),
    // ---- files, previews, emoji
    ("w/files", "-", "files_write"),
    ("w/storage", "admin", "-"),
    ("w/files/{f}", "files_read", "files_write"),
    ("w/files/{f}/upload/{t}", "-", "public"),
    ("w/files/{f}/complete", "-", "files_write"),
    ("w/files/{f}/content", "files_read", "-"),
    ("w/files/{f}/preview", "files_read", "files_write"),
    ("w/files/{f}/transcript", "-", "files_write"),
    ("w/files/{f}/public-link", "files_read", "files_write"),
    ("w/snippets", "-", "documents_write"),
    ("w/snippets/{f}", "-", "documents_write"),
    ("w/previews/{sha}", "files_read", "-"),
    ("w/emoji", "emoji_read", "emoji_write"),
    ("w/emoji/{name}", "-", "emoji_write"),
    // ---- documents and lists
    ("w/documents", "files_read", "documents_write"),
    ("w/documents/{id}", "files_read", "documents_write"),
    ("w/documents/{id}/shares", "files_read", "documents_write"),
    ("w/documents/{id}/shares/{sid}", "-", "documents_write"),
    ("w/documents/{id}/access", "files_read", "documents_write"),
    ("w/documents/{id}/content", "-", "documents_write"),
    ("w/documents/{id}/blocks", "-", "documents_write"),
    ("w/documents/{id}/ops", "-", "documents_write"),
    ("w/documents/{id}/revisions", "files_read", "-"),
    ("w/documents/{id}/revisions/{n}", "files_read", "-"),
    (
        "w/documents/{id}/revisions/{n}/restore",
        "-",
        "documents_write",
    ),
    ("w/documents/{id}/presence", "-", "documents_write"),
    ("w/documents/{id}/comments", "files_read", "documents_write"),
    ("w/documents/{id}/comments/{cid}", "-", "documents_write"),
    ("w/lists", "lists_read", "lists_write"),
    ("w/lists/{id}", "lists_read", "lists_write"),
    ("w/lists/{id}/columns", "-", "lists_write"),
    ("w/lists/{id}/rows", "lists_read", "lists_write"),
    ("w/lists/{id}/rows.csv", "lists_read", "-"),
    ("w/list-imports/{id}", "lists_read", "-"),
    ("w/lists/{id}/rows/{row}", "-", "lists_write"),
    ("w/lists/{id}/rows/{row}/follow", "-", "lists_write"),
    (
        "w/lists/{id}/rows/{row}/comments",
        "lists_read",
        "lists_write",
    ),
    ("w/lists/{id}/rows/{row}/comments/{cid}", "-", "lists_write"),
    ("w/lists/{id}/views/{view}", "-", "lists_write"),
    (
        "w/lists/{id}/views/{view}/order",
        "lists_read",
        "lists_write",
    ),
    ("w/lists/{id}/shares", "lists_read", "lists_write"),
    ("w/lists/{id}/shares/{share}", "-", "lists_write"),
    // ---- bot automation
    ("w/subscriptions", "subscriptions", "subscriptions"),
    ("w/subscriptions/{id}", "-", "subscriptions"),
    ("w/subscriptions/{id}/rotate", "-", "subscriptions"),
    ("w/commands", "channels_read", "commands"),
    ("w/commands/{name}", "-", "commands"),
    ("w/commands/{name}/invoke", "-", "chat_write"),
    ("w/responses/{h}", "-", "commands"),
    ("w/shortcuts", "channels_read", "commands"),
    ("w/shortcuts/{bot}/{id}", "-", "commands"),
    ("w/shortcuts/{bot}/{id}/invoke", "-", "chat_write"),
    ("w/workflow-steps", "channels_read", "workflow_steps"),
    ("w/workflow-steps/{bot}/{name}", "-", "workflow_steps"),
    (
        "w/workflow-runs/{run}/steps/{i}/complete",
        "-",
        "workflow_steps",
    ),
    (
        "w/workflow-runs/{run}/steps/{i}/fail",
        "-",
        "workflow_steps",
    ),
    ("w/workflows", "channels_read", "workflow_steps"),
    ("w/workflows/{id}", "channels_read", "workflow_steps"),
    ("w/workflows/{id}/publish", "-", "workflow_steps"),
    ("w/workflows/{id}/unpublish", "-", "workflow_steps"),
    ("w/workflows/{id}/takeover", "-", "admin"),
    ("w/workflows/{id}/run", "-", "workflow_steps"),
    ("w/workflows/{id}/webhook/rotate", "-", "workflow_steps"),
    ("w/workflows/{id}/versions", "channels_read", "-"),
    ("w/workflows/{id}/runs", "channels_read", "-"),
    ("w/workflows/{id}/runs/{run}", "channels_read", "-"),
    ("w/workflow-shortcuts", "channels_read", "-"),
    ("w/forms/{h}", "-", "views_write"),
    ("w/forms/{h}/actions/{a}", "-", "chat_write"),
    ("w/forms/{h}/options", "-", "chat_write"),
    ("w/forms/{h}/images/{n}", "files_read", "-"),
    ("w/views/{v}", "-", "views_write"),
    ("w/views/{v}/push", "-", "views_write"),
    ("w/bots/{id}/home", "users_read", "views_write"),
    ("w/bots/{id}/home/{u}", "-", "views_write"),
    ("w/bots/{id}/home/actions/{a}", "-", "chat_write"),
];

/// Segments of `path` after the version prefix, without empty ones.
fn segments(path: &str) -> Vec<&str> {
    let rest = path.find("/v1/").map_or(path, |i| &path[i + 1..]);
    rest.split('/').filter(|s| !s.is_empty()).collect()
}

fn is_param(s: &str) -> bool {
    s.starts_with('{') && s.ends_with('}')
}

/// How well `pattern` fits `seg` (the number of literal segments that match),
/// or `None` when it does not fit. It allocates nothing: every request of a
/// browser session goes through the table.
fn fit(pattern: &str, seg: &[&str]) -> Option<usize> {
    let (pattern, mut score, seg) = match (pattern.strip_prefix("w/"), seg) {
        (Some(rest), ["v1", "workspaces", _, seg @ ..]) => (rest, 2, seg),
        (Some(_), _) => return None,
        (None, _) => (pattern, 0, seg),
    };
    let mut seg = seg.iter();
    for p in pattern.split('/') {
        let s = seg.next()?;
        if is_param(p) {
            continue;
        }
        if p != *s {
            return None;
        }
        score += 1;
    }
    seg.next().is_none().then_some(score)
}

/// A row of [`TABLE`].
pub type Row = (&'static str, &'static str, &'static str);

/// The table row for `path`: the best fitting pattern.
pub fn row_for(path: &str) -> Option<Row> {
    let seg = segments(path);
    TABLE
        .iter()
        .filter_map(|r| fit(r.0, &seg).map(|s| (s, *r)))
        .max_by_key(|(s, _)| *s)
        .map(|(_, r)| r)
}

fn need_in(method: &Method, (pattern, r, w): Row) -> Need {
    // Deleting a conversation stays an administration action.
    if *method == Method::DELETE && pattern == "w/conversations/{c}" {
        return Need::Admin;
    }
    let read = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    match need_of(if read { r } else { w }) {
        Need::NoSuch => Need::Admin,
        n => n,
    }
}

/// What a request needs, from its method and path. A route missing from the
/// table needs `admin` (the table test keeps that from happening).
pub fn need(method: &Method, path: &str) -> Need {
    row_for(path).map_or(Need::Admin, |row| need_in(method, row))
}

/// `admin` calls of the table that a member may make for what is theirs, by
/// method and pattern. A session without the `admin` scope is let through, and
/// the handler refuses an administrator there or has the store count them as a
/// member.
const MEMBERS_OWN: &[(&str, &str)] = &[
    ("POST", "v1/admin/workspaces"),
    ("POST", "v1/admin/invites/{id}/resend"),
    ("POST", "w/admin/invites"),
    ("DELETE", "w/app-grants/{id}"),
    ("GET", "w/integrations"),
    ("DELETE", "w/integrations/{id}"),
    ("GET", "w/integrations/requests"),
    ("POST", "w/integrations/requests"),
    ("POST", "w/webhooks"),
    ("PATCH", "w/webhooks/{id}"),
    ("DELETE", "w/webhooks/{id}"),
    ("POST", "w/webhooks/{id}/rotate"),
];

/// Rows with a scope of their own for bots and personal tokens, where a person
/// signed in is always administering.
const PEOPLE_ADMINISTER: &[&str] = &[
    "w/subscriptions",
    "w/subscriptions/{id}",
    "w/subscriptions/{id}/rotate",
];

/// Whether a session (which has no named scopes: `chat`, or `chat admin`)
/// needs `admin` for a request. The role is checked besides, by the store. A
/// path that is not in the table is an extension's, which decides for itself.
pub fn session_needs_admin(method: &Method, path: &str) -> bool {
    let Some(row) = row_for(path) else {
        return false;
    };
    let verb = match *method {
        Method::HEAD => "GET",
        _ => method.as_str(),
    };
    PEOPLE_ADMINISTER.contains(&row.0)
        || (need_in(method, row) == Need::Admin && !MEMBERS_OWN.contains(&(verb, row.0)))
}

/// Whether a principal's scope string allows a request that needs `need`.
pub fn allows(principal_scope: &str, need: Need) -> bool {
    let has = |s: &str| principal_scope.split_whitespace().any(|x| x == s);
    match need {
        Need::Public => true,
        Need::Free => principal_scope.split_whitespace().next().is_some(),
        Need::Admin => has("admin"),
        Need::Scope(s) => has("admin") || has(s),
        Need::NoSuch => false,
    }
}

/// The scope a token needs to hear a durable event of the log by `kind` on its
/// event socket (live and replayed); `""` for the member's own state, which
/// every token hears. A kind not listed needs `admin`: a new kind is hidden
/// until it is given a scope here.
pub fn socket_event_scope(kind: &str) -> &'static str {
    match kind {
        "message_posted"
        | "message_updated"
        | "message_deleted"
        | "thread_updated"
        | "read_marker"
        | "mentions_changed"
        | "thread_inbox_changed"
        | "thread_read_marker"
        | "saved_changed"
        | "saved_due"
        | "scheduled_changed"
        | "templates_changed"
        | "activity_added"
        | "reminders_changed"
        | "reminder_due" => "history_read",
        "reaction_changed" => "reactions_read",
        "conversation_updated"
        | "conversation_removed"
        | "workspace_updated"
        | "group_updated"
        | "group_removed"
        | "bookmarks_changed"
        | "commands_changed"
        | "shortcuts_changed"
        | "workflow_changed"
        | "call_started"
        | "call_updated"
        | "call_ended"
        | "call_participant_removed"
        | "call_guest_waiting"
        | "call_guest_admitted"
        | "call_guest_left"
        | "policies_changed"
        | "capabilities_changed" => "channels_read",
        "member_updated" => "users_read",
        "dnd_changed" => "dnd_read",
        "emoji_changed" => "emoji_read",
        "user_groups_changed" => "usergroups_read",
        "pins_changed" => "pins_read",
        "file_deleted" | "file_updated" | "document_updated" | "document_removed"
        | "document_ops" | "document_comment" => "files_read",
        "list_updated" | "list_removed" | "list_row_comment" => "lists_read",
        // The member's own state and what is addressed to them.
        "prefs_changed"
        | "draft_changed"
        | "stars_changed"
        | "sections_changed"
        | "sidebar_prefs_changed"
        | "keywords_changed"
        | "email_prefs_changed"
        | "notification_settings_changed"
        | "preferences_changed"
        | "activity_read"
        | "call_ring"
        | "call_ring_cancelled"
        | "subscription_disabled"
        | "invite_request_added"
        | "invite_request_decided" => "",
        _ => "admin",
    }
}

/// Whether a token's scope string hears an event of `kind` on its socket.
pub fn hears(principal_scope: &str, kind: &str) -> bool {
    match socket_event_scope(kind) {
        "" => true,
        need => allows(principal_scope, Need::Scope(need)),
    }
}

/// The scope an event type needs when it is subscribed to (§9.9.6): the read
/// scope that covers the data of the event.
pub fn event_scope(event: &str) -> &'static str {
    match event {
        "message_posted"
        | "message_updated"
        | "message_deleted"
        | "app_mentioned"
        | "message_metadata_posted" => "history_read",
        "link_shared" => "chat_write",
        "file_shared" => "files_write",
        "reaction_changed" => "reactions_read",
        "command_invoked" | "interaction" => "commands",
        "member_joined"
        | "member_left"
        | "conversation_created"
        | "conversation_renamed"
        | "conversation_archived"
        | "conversation_unarchived"
        | "conversation_topic_changed"
        | "conversation_deleted" => "channels_read",
        "pin_added" | "pin_removed" => "pins_read",
        "emoji_changed" => "emoji_read",
        "user_profile_changed" | "user_joined" | "user_status_changed" => "users_read",
        "user_group_changed" => "usergroups_read",
        // The app's own lifecycle: the subscription scope is all it needs.
        _ => "subscriptions",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn named_scopes_stand_alone() {
        assert_eq!(expand(&v(&["chat_write"])).unwrap(), v(&["chat_write"]));
        assert!(expand(&v(&["nope"])).is_err());
        assert!(expand(&v(&["read"])).is_err());
        assert!(expand(&[]).is_err());
    }

    #[test]
    fn every_table_scope_is_a_named_scope() {
        for (p, r, w) in TABLE {
            for s in [r, w] {
                if let Need::Scope(n) = need_of(s) {
                    assert!(NAMED.contains(&n), "{p}: {n}");
                }
            }
        }
    }

    #[test]
    fn the_literal_wins() {
        let n = need(&Method::POST, "/v1/workspaces/w_1/conversations/direct");
        assert_eq!(n, Need::Scope("channels_manage"));
        let n = need(
            &Method::GET,
            "/v1/workspaces/w_1/conversations/c_1/messages",
        );
        assert_eq!(n, Need::Scope("history_read"));
    }

    #[test]
    fn a_session_needs_admin_for_administration_only() {
        let w = |rest: &str| format!("/v1/workspaces/w_1/{rest}");
        for (m, path) in [
            (Method::POST, w("groups")),
            (Method::GET, w("storage")),
            (Method::HEAD, w("storage")),
            (Method::DELETE, w("conversations/c_1")),
            (Method::GET, w("subscriptions")),
            (Method::POST, w("subscriptions/s_1/rotate")),
            (Method::GET, "/v1/admin/workspaces".into()),
            // A method the table does not name is refused, not let through.
            (Method::POST, w("integration-log")),
        ] {
            assert!(session_needs_admin(&m, &path), "{m} {path}");
        }
        for (m, path) in [
            (Method::GET, w("groups")),
            (Method::PATCH, w("conversations/c_1")),
            (Method::HEAD, w("integrations")),
            (Method::POST, "/v1/admin/workspaces".into()),
            // An extension's own route.
            (Method::POST, w("billing/plan")),
        ] {
            assert!(!session_needs_admin(&m, &path), "{m} {path}");
        }
        for (m, pattern) in MEMBERS_OWN {
            let row = TABLE.iter().find(|r| r.0 == *pattern).unwrap();
            let m = Method::from_bytes(m.as_bytes()).unwrap();
            assert_eq!(need_in(&m, *row), Need::Admin, "{m} {pattern}");
        }
        for p in PEOPLE_ADMINISTER {
            assert!(TABLE.iter().any(|r| r.0 == *p), "{p}");
        }
    }

    /// Every durable event kind has a socket scope, and a token with the
    /// reads `admin` is stored with hears each one that is not a write event.
    #[test]
    fn every_socket_event_has_a_scope() {
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../core/protocol/src/realtime.rs"),
        )
        .unwrap();
        let events = &src[src.find("Event / KnownEvent").unwrap()
            ..src.find("Ephemeral / KnownEphemeral").unwrap()];
        let mut kinds = vec![];
        for part in events.split("= \"").skip(1) {
            kinds.push(part[..part.find('"').unwrap()].to_owned());
        }
        assert!(kinds.len() > 50, "{} kinds", kinds.len());
        let read = READ_SET.join(" ");
        for k in kinds {
            let need = socket_event_scope(&k);
            assert_ne!(need, "admin", "{k} has no socket scope");
            assert!(NAMED.contains(&need) || need.is_empty(), "{k}: {need}");
            if need.is_empty() || is_read_only(need) {
                assert!(hears(&read, &k), "the reads lose {k}");
            }
        }
        assert!(!hears("history_read", "reaction_changed"));
        assert!(hears("history_read", "stars_changed"));
        assert!(hears("admin", "pins_changed"));
    }

    #[test]
    fn events_map_to_read_scopes() {
        assert_eq!(event_scope("pin_added"), "pins_read");
        assert_eq!(event_scope("file_shared"), "files_write");
        assert_eq!(event_scope("app_uninstalled"), "subscriptions");
    }
}
