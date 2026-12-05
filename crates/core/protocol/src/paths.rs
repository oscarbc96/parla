//! Path builders for every endpoint. Paths start with `/v1` and are appended
//! to `api_url` (or `events_url` for [`events`]); discovery is the only path
//! relative to the address the user typed.

use crate::encode_component as enc;

pub const DISCOVERY: &str = "/.well-known/parla";
pub const SESSION: &str = "/v1/session";
/// `PUT`: this device's call identity key (§9.5.3).
pub const CALL_IDENTITY: &str = "/v1/devices/current/call-identity";
pub const DEVICES: &str = "/v1/devices";
pub const ADMIN_WORKSPACES: &str = "/v1/admin/workspaces";

pub fn device(id: &str) -> String {
    format!("/v1/devices/{}", enc(id))
}
pub fn permalink(uuid: &str) -> String {
    format!("/v1/permalinks/{}", enc(uuid))
}
pub fn me_profile() -> &'static str {
    "/v1/me/profile"
}
pub fn me_status() -> &'static str {
    "/v1/me/status"
}
pub fn me_presence() -> &'static str {
    "/v1/me/presence"
}
pub fn me_dnd() -> &'static str {
    "/v1/me/dnd"
}
/// Conventional base of an extension's endpoints.
pub fn extension(name: &str) -> String {
    format!("/v1/ext/{}", enc(name))
}

/// `/v1/workspaces/{w}`.
pub fn workspace(w: &str) -> String {
    format!("/v1/workspaces/{}", enc(w))
}

macro_rules! ws {
    ($($(#[$m:meta])* $name:ident($($arg:ident : $ty:ty),*) => $fmt:literal;)+) => {
        $($(#[$m])* pub fn $name(w: &str $(, $arg: $ty)*) -> String {
            format!(concat!("/v1/workspaces/{}", $fmt), enc(w) $(, $arg)*)
        })+
    };
}

/// WebSocket path with its query (§10.1); append to `events_url`.
pub fn events(w: &str, after: u64, epoch: &str) -> String {
    format!(
        "/v1/workspaces/{}/events?after={after}&epoch={}",
        enc(w),
        enc(epoch)
    )
}

fn c_(s: &str) -> String {
    enc(s)
}

ws! {
    bootstrap() => "/bootstrap";
    counts() => "/counts";
    settings() => "/settings";
    conversations() => "/conversations";
    direct() => "/conversations/direct";
    threads_inbox() => "/threads";
    groups() => "/groups";
    members() => "/members";
    dnd() => "/dnd";
    user_groups() => "/user-groups";
    files() => "/files";
    search_messages() => "/search/messages";
    search_files() => "/search/files";
    search_conversations() => "/search/conversations";
    saved() => "/saved";
    scheduled() => "/scheduled";
    reminders() => "/reminders";
    emoji() => "/emoji";
    calls() => "/calls";
    admin_members() => "/admin/members";
    admin_invites() => "/admin/invites";
}

macro_rules! ws_enc {
    ($($name:ident($($arg:ident),*) => $fmt:literal;)+) => {
        $(pub fn $name(w: &str $(, $arg: &str)*) -> String {
            format!(concat!("/v1/workspaces/{}", $fmt), enc(w) $(, c_($arg))*)
        })+
    };
}

ws_enc! {
    conversation(c) => "/conversations/{}";
    join(c) => "/conversations/{}/join";
    leave(c) => "/conversations/{}/leave";
    conversation_members(c) => "/conversations/{}/members";
    conversation_member(c, u) => "/conversations/{}/members/{}";
    conversation_prefs(c) => "/conversations/{}/prefs";
    messages(c) => "/conversations/{}/messages";
    typing(c) => "/conversations/{}/typing";
    read(c) => "/conversations/{}/read";
    pins(c) => "/conversations/{}/pins";
    bookmarks(c) => "/conversations/{}/bookmarks";
    bookmark(c, id) => "/conversations/{}/bookmarks/{}";
    start_call(c) => "/conversations/{}/calls";
    group(g) => "/groups/{}";
    member_profile(u) => "/members/{}/profile";
    user_group(id) => "/user-groups/{}";
    file(id) => "/files/{}";
    file_complete(id) => "/files/{}/complete";
    file_content(id) => "/files/{}/content";
    scheduled_item(id) => "/scheduled/{}";
    reminder(id) => "/reminders/{}";
    reminder_complete(id) => "/reminders/{}/complete";
    reminder_snooze(id) => "/reminders/{}/snooze";
    scheduled_send(id) => "/scheduled/{}/send";
    emoji_item(name) => "/emoji/{}";
    call(id) => "/calls/{}";
    call_join(id) => "/calls/{}/join";
    call_leave(id) => "/calls/{}/leave";
    call_decline(id) => "/calls/{}/decline";
    call_state(id) => "/calls/{}/state";
    call_e2ee_group(id) => "/calls/{}/e2ee/group";
    call_e2ee_key_packages(id) => "/calls/{}/e2ee/key-packages";
    call_e2ee_commits(id) => "/calls/{}/e2ee/commits";
    admin_member(u) => "/admin/members/{}";
    admin_invite(id) => "/admin/invites/{}";
}

macro_rules! ws_ts {
    ($($name:ident($($arg:ident),*; $ts:ident) => $fmt:literal;)+) => {
        $(pub fn $name(w: &str $(, $arg: &str)*, $ts: u64) -> String {
            format!(concat!("/v1/workspaces/{}", $fmt), enc(w) $(, c_($arg))*, $ts)
        })+
    };
}

ws_ts! {
    message(c; ts) => "/conversations/{}/messages/{}";
    thread(c; root) => "/conversations/{}/threads/{}";
    thread_follow(c; root) => "/conversations/{}/threads/{}/follow";
    thread_read(c; root) => "/conversations/{}/threads/{}/read";
    pin(c; ts) => "/conversations/{}/pins/{}";
    saved_item(c; ts) => "/saved/{}/{}";
}

/// `.../messages/{ts}/reactions/{emoji}`; the emoji is percent-encoded.
pub fn reaction(w: &str, c: &str, ts: u64, emoji: &str) -> String {
    format!("{}/reactions/{}", message(w, c, ts), enc(emoji))
}
