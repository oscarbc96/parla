//! Automation: bots, slash commands, response handles,
//! interactive controls, event subscriptions with their delivery queue, and
//! automatic replies (protocol 9.9).
//!
//! A bot is a user with `is_bot`; its tokens are personal access tokens owned
//! by that user. Secrets (tokens, handles) are stored hashed; a subscription
//! secret is stored as is because it signs outgoing requests.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{Content, EditMessage, Message, PostMessage};
use serde_json::{Value, json};

use super::admin;
use super::clock::new_id;
use super::content::{normalize, valid_action_id};
use super::creds::{PAT_CAP, PatRow};
use super::error::{Result, StoreError};
use super::jobs;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, EventRow, NewUser, Perms};
use crate::auth::tokens::{random_token, sha256_hex};

pub const KIND_SUB_DELIVERY: &str = "sub_delivery";
/// Purpose of the sealed signing secrets of subscriptions.
const SUB_SEAL: &str = "subscription.secret";

/// Live bots per workspace.
pub const MAX_BOTS: i64 = 100;
/// Live tokens per bot.
pub const MAX_BOT_TOKENS: i64 = 10;
/// Commands per bot.
pub const MAX_COMMANDS: i64 = 50;
/// Subscriptions per bot.
pub const MAX_SUBSCRIPTIONS: i64 = 5;
/// Undelivered events per subscription.
pub const MAX_QUEUE: i64 = 100;
/// Consecutive failed attempts that disable a subscription.
pub const DISABLE_AFTER: i64 = 10;
/// Rules per workspace.
pub const MAX_AUTO_REPLIES: i64 = 100;
/// A command handle works for this long.
pub const COMMAND_TTL_US: u64 = 30 * 60 * 1_000_000;
/// An interaction handle works for this long.
pub const INTERACTION_TTL_US: u64 = 30 * 60 * 1_000_000;
/// Answers one command handle accepts.
pub const COMMAND_USES: i64 = 5;
/// Answers one interaction handle accepts.
pub const INTERACTION_USES: i64 = 5;
/// Event types a subscription may ask for.
pub const SUB_EVENTS: &[&str] = &[
    "message_posted",
    "message_updated",
    "message_deleted",
    "reaction_changed",
    "command_invoked",
    "interaction",
    "member_joined",
    "member_left",
    "conversation_created",
    "conversation_renamed",
    "conversation_archived",
    "conversation_unarchived",
    "file_shared",
    "pin_added",
    "pin_removed",
    "emoji_changed",
    "user_profile_changed",
    "user_joined",
    "app_mentioned",
    "message_metadata_posted",
    "home_opened",
    "app_uninstalled",
    "tokens_revoked",
    "link_shared",
    "user_group_changed",
    "conversation_topic_changed",
    "user_status_changed",
    "conversation_deleted",
];

/// The commands the server carries out itself: name, description, usage.
pub const BUILTINS: &[(&str, &str, &str)] = &[
    ("archive", "Archive this conversation", ""),
    ("away", "Toggle your away state", ""),
    (
        "dnd",
        "Pause notifications for some minutes, or turn it off",
        "<minutes>|off",
    ),
    ("invite", "Add people to this conversation", "@handle ..."),
    ("join", "Join a public channel", "#channel"),
    ("leave", "Leave this conversation", ""),
    ("me", "Post an action in the third person", "<text>"),
    ("msg", "Send a direct message", "@handle <text>"),
    ("mute", "Mute this conversation, or unmute it", "[off]"),
    (
        "remind",
        "Set a reminder for yourself",
        "in <n> minutes|hours|days <text>",
    ),
    (
        "remove",
        "Remove a person from this conversation",
        "@handle",
    ),
    ("rename", "Rename this conversation", "<name>"),
    ("shrug", "Post a shrug", "[text]"),
    (
        "status",
        "Set your status text, or clear it",
        "<text>|clear",
    ),
    ("topic", "Set the topic of this conversation", "<text>"),
    ("who", "List the people in this conversation", ""),
];

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

pub(crate) fn is_bot(conn: &Connection, user: &str) -> Result<bool> {
    Ok(conn
        .query_row("SELECT is_bot FROM users WHERE id = ?1", [user], |r| {
            r.get::<_, bool>(0)
        })
        .optional()?
        .unwrap_or(false))
}

/// Only bots (and webhooks, which skip this check) may post controls.
pub(crate) fn require_actions_right(conn: &Connection, user: &str, c: &Content) -> Result<()> {
    if super::content::has_actions(c) && !is_bot(conn, user)? {
        return Err(StoreError::Forbidden(
            "only bots and webhooks may post interactive controls".into(),
        ));
    }
    Ok(())
}

pub(crate) fn is_admin_role(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

/// Whether the caller acts as an administrator of what belongs to other
/// members: the role, in a session or token that holds the `admin` scope
/// (`admin`). A browser session never holds it, so there an administrator
/// counts as a member: other people's bots, tokens, commands and workflows are
/// not theirs to see or change.
pub(crate) fn administers(role: &str, admin: bool) -> bool {
    admin && is_admin_role(role)
}

// ---------------------------------------------------------------- bots

#[derive(Clone, Debug)]
pub struct BotRow {
    pub id: String,
    pub handle: String,
    pub display_name: String,
    pub description: String,
    pub avatar_url: Option<String>,
    pub owner: String,
    pub created: u64,
    pub deactivated: bool,
}

impl BotRow {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id, "handle": self.handle, "display_name": self.display_name,
            "description": self.description, "avatar_url": self.avatar_url,
            "owner": self.owner, "created": self.created, "deactivated": self.deactivated,
        })
    }
}

pub(crate) fn bot_row(conn: &Connection, ws: &str, id: &str) -> Result<BotRow> {
    let r = conn
        .query_row(
            "SELECT b.id, u.handle, u.display_name, b.description, b.avatar_file, b.owner, b.created, u.deactivated
             FROM bots b JOIN users u ON u.id = b.id
             WHERE b.id = ?1 AND b.workspace = ?2 AND b.deleted = 0",
            [id, ws],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("bot".into()))?;
    Ok(BotRow {
        avatar_url: r.4.and_then(|f| admin::file_url(conn, ws, &f)),
        id: r.0,
        handle: r.1,
        display_name: r.2,
        description: r.3,
        owner: r.5,
        created: u(r.6),
        deactivated: r.7 != 0,
    })
}

/// The bot, for its owner and for whoever [`administers`] the workspace;
/// `not_found` for everyone else.
pub(crate) fn manage(
    conn: &Connection,
    ws: &str,
    actor: &str,
    admin: bool,
    id: &str,
) -> Result<BotRow> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    let b = bot_row(conn, ws, id)?;
    if b.owner == actor || administers(&role, admin) {
        Ok(b)
    } else {
        Err(StoreError::NotFound("bot".into()))
    }
}

pub(crate) fn check_text(v: &str, what: &str, min: usize, max: usize) -> Result<()> {
    let n = v.trim().chars().count();
    if n < min || v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(bad(&format!("{what} is {min} to {max} characters")));
    }
    Ok(())
}

fn pat_row(r: &crate::db::Row) -> rusqlite::Result<PatRow> {
    let scopes: String = r.get(3)?;
    Ok(PatRow {
        id: r.get(0)?,
        name: r.get(1)?,
        prefix: r.get(2)?,
        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        expires: r.get::<_, Option<i64>>(4)?.map(u),
        created: u(r.get(5)?),
        last_used: r.get::<_, Option<i64>>(6)?.map(u),
    })
}

pub(crate) fn insert_pat(
    tx: &Tx,
    bot: &str,
    name: &str,
    prefix: &str,
    hash: &str,
    scopes: &[String],
    expires: Option<u64>,
) -> Result<PatRow> {
    let live: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM pats WHERE user = ?1 AND revoked = 0",
        [bot],
        |r| r.get(0),
    )?;
    if live >= MAX_BOT_TOKENS.min(PAT_CAP) {
        return Err(StoreError::Conflict(format!(
            "at most {MAX_BOT_TOKENS} live tokens per bot"
        )));
    }
    let id = new_id(admin::PAT_PREFIX);
    tx.conn.execute(
        "INSERT INTO pats (id, user, name, prefix, hash, scopes, expires, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            bot,
            name,
            prefix,
            hash,
            scopes.join(" "),
            expires.map(i),
            i(tx.now)
        ],
    )?;
    Ok(tx.conn.query_row(
        "SELECT id, name, prefix, scopes, expires, created, last_used FROM pats WHERE id = ?1",
        [&id],
        pat_row,
    )?)
}

// ---------------------------------------------------------------- handles

/// What a response handle stands for.
#[derive(Clone, Debug)]
pub(crate) struct Handle {
    pub(crate) hash: String,
    pub(crate) workspace: String,
    pub(crate) bot: String,
    pub(crate) kind: String,
    pub(crate) user: String,
    pub(crate) conversation: String,
    pub(crate) thread_root: u64,
    pub(crate) message_ts: u64,
    pub(crate) expires: u64,
    pub(crate) uses_left: i64,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn new_handle(
    tx: &Tx,
    ws: &str,
    bot: &str,
    kind: &str,
    user: &str,
    conv: &str,
    thread_root: u64,
    message_ts: u64,
) -> Result<(String, u64)> {
    let (ttl, uses) = if kind == "command" {
        (COMMAND_TTL_US, COMMAND_USES)
    } else {
        (INTERACTION_TTL_US, INTERACTION_USES)
    };
    // Expired handles stay for an hour so a late answer is `gone`, not unknown.
    tx.conn.execute(
        "DELETE FROM response_handles WHERE expires < ?1",
        [i(tx.now.saturating_sub(3_600_000_000))],
    )?;
    let handle = format!("rh_{}", random_token(24));
    let expires = tx.now + ttl;
    tx.conn.execute(
        "INSERT INTO response_handles (hash, workspace, bot, kind, user, conversation, thread_root, message_ts, expires, uses_left)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![sha256_hex(&handle), ws, bot, kind, user, conv, i(thread_root), i(message_ts), i(expires), uses],
    )?;
    Ok((handle, expires))
}

pub(crate) fn load_handle(conn: &Connection, ws: &str, bot: &str, handle: &str) -> Result<Handle> {
    let h = sha256_hex(handle);
    let row = conn
        .query_row(
            "SELECT hash, workspace, bot, kind, user, conversation, thread_root, message_ts, expires, uses_left
             FROM response_handles WHERE hash = ?1",
            [&h],
            |r| {
                Ok(Handle {
                    hash: r.get(0)?,
                    workspace: r.get(1)?,
                    bot: r.get(2)?,
                    kind: r.get(3)?,
                    user: r.get(4)?,
                    conversation: r.get(5)?,
                    thread_root: u(r.get(6)?),
                    message_ts: u(r.get(7)?),
                    expires: u(r.get(8)?),
                    uses_left: r.get(9)?,
                })
            },
        )
        .optional()?;
    match row {
        Some(r) if r.bot == bot && r.workspace == ws => Ok(r),
        _ => Err(StoreError::NotFound("response handle".into())),
    }
}

/// What answering through a handle came to.
#[derive(Debug)]
pub enum Responded {
    /// Show this to `user` only (an ephemeral event, never stored).
    Ephemeral {
        conversation: String,
        thread_root: Option<u64>,
        user: String,
        bot: String,
        text: String,
        content: Content,
    },
    /// The message that was posted; its events carry it.
    Posted(Message),
    /// The message after the update.
    Edited(Message),
}

/// Where answering through a handle lands, for the checks that run before
/// the answer commits.
#[derive(Debug)]
pub struct ResponseTarget {
    pub conversation: String,
    pub thread_root: Option<u64>,
    /// `command` or `interaction`.
    pub kind: String,
    pub message_ts: u64,
}

// ---------------------------------------------------------------- commands

#[derive(Clone, Debug)]
pub struct CommandRow {
    pub name: String,
    pub description: String,
    pub usage: String,
    pub bot: Option<String>,
    pub created: u64,
}

impl CommandRow {
    pub fn json(&self) -> Value {
        json!({
            "name": self.name, "description": self.description, "usage": self.usage,
            "builtin": self.bot.is_none(), "bot": self.bot, "created": self.created,
        })
    }
}

fn valid_command_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

fn command_row(conn: &Connection, ws: &str, name: &str) -> Result<Option<CommandRow>> {
    Ok(conn
        .query_row(
            "SELECT name, description, usage, bot, created FROM commands WHERE workspace = ?1 AND name = ?2",
            [ws, name],
            |r| {
                Ok(CommandRow {
                    name: r.get(0)?,
                    description: r.get(1)?,
                    usage: r.get(2)?,
                    bot: r.get(3)?,
                    created: u(r.get(4)?),
                })
            },
        )
        .optional()?)
}

fn commands_changed(tx: &mut Tx, ws: &str) -> Result<()> {
    tx.emit(ws, None, Audience::Workspace, "commands_changed", json!({}))
}

/// The data of an invocation, for delivery.
#[derive(Clone, Debug)]
pub struct Invocation {
    pub bot: String,
    pub data: Value,
    pub deadline: u64,
    pub id: String,
}

// ---------------------------------------------------------------- subscriptions

/// The bot, for its owner only. An admin who is not the owner is refused:
/// minting credentials for a bot would let them read what the bot reads.
fn own(conn: &Connection, ws: &str, actor: &str, admin: bool, id: &str) -> Result<BotRow> {
    let b = manage(conn, ws, actor, admin, id)?;
    if b.owner == actor {
        Ok(b)
    } else {
        Err(StoreError::Forbidden(
            "only the bot's owner may do that; an admin can take the bot over".into(),
        ))
    }
}

/// An integration's bot gets tokens only through the OAuth exchange (scopes
/// capped to what was granted), never minted by a person.
fn no_integration_bot(conn: &Connection, bot: &str) -> Result<()> {
    let is: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM integrations WHERE bot = ?1)",
        [bot],
        |r| r.get(0),
    )?;
    if is {
        return Err(StoreError::Forbidden(
            "an integration's tokens come from its OAuth exchange only".into(),
        ));
    }
    Ok(())
}

/// Revokes the tokens, disables the subscriptions and deactivates the bots
/// `owner` owns (in `ws`, or in every workspace), and ends the codes with which
/// they let an app in but that it has not exchanged. Returns the bots.
pub(crate) fn retire_bots_of(tx: &mut Tx, ws: Option<&str>, owner: &str) -> Result<Vec<String>> {
    // Every deactivation of a person comes through here: their devices stop
    // counting as active (and their rows go).
    tx.conn
        .execute("DELETE FROM device_activity WHERE user = ?1", [owner])?;
    super::flows::retire_workflows_of(tx, ws, owner)?;
    super::identity::withdraw_app_codes(tx.conn, ws, owner)?;
    let bots: Vec<(String, String)> = {
        let mut st = tx.conn.prepare(
            "SELECT id, workspace FROM bots WHERE owner = ?1 AND deleted = 0 AND (?2 IS NULL OR workspace = ?2)",
        )?;
        st.query_map(params![owner, ws], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (bot, w) in &bots {
        tx.conn
            .execute("UPDATE pats SET revoked = 1 WHERE user = ?1", [bot])?;
        tx.conn.execute(
            "UPDATE subscriptions SET state = 'disabled' WHERE bot = ?1",
            [bot],
        )?;
        tx.conn
            .execute("UPDATE users SET deactivated = 1 WHERE id = ?1", [bot])?;
        tx.emit(
            w,
            None,
            Audience::Workspace,
            "member_updated",
            json!({ "user": bot }),
        )?;
    }
    Ok(bots.into_iter().map(|(b, _)| b).collect())
}

#[derive(Clone, Debug)]
pub struct SubRow {
    pub id: String,
    pub workspace: String,
    pub bot: String,
    pub url: String,
    pub secret: String,
    pub events: Vec<String>,
    pub state: String,
    pub failures: i64,
    pub dropped: i64,
    pub pending: i64,
    pub created: u64,
    pub include_bots: bool,
}

impl SubRow {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id, "bot": self.bot, "url": self.url, "events": self.events,
            "state": self.state, "failures": self.failures, "dropped": self.dropped,
            "pending": self.pending, "created": self.created, "include_bots": self.include_bots,
        })
    }
}

const SUB_COLS: &str = "s.id, s.workspace, s.bot, s.url, s.secret, s.events, s.state, s.failures, s.dropped, s.created,
     (SELECT COUNT(*) FROM sub_deliveries d WHERE d.subscription = s.id), s.include_bots";

fn sub_map(r: &crate::db::Row) -> rusqlite::Result<SubRow> {
    let events: String = r.get(5)?;
    Ok(SubRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        bot: r.get(2)?,
        url: r.get(3)?,
        secret: r.get(4)?,
        events: events.split_whitespace().map(str::to_owned).collect(),
        state: r.get(6)?,
        failures: r.get(7)?,
        dropped: r.get(8)?,
        created: u(r.get(9)?),
        pending: r.get(10)?,
        include_bots: r.get::<_, i64>(11)? != 0,
    })
}

pub(crate) fn sub_by_id(conn: &Connection, id: &str) -> Result<SubRow> {
    conn.query_row(
        &format!("SELECT {SUB_COLS} FROM subscriptions s WHERE s.id = ?1"),
        [id],
        sub_map,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("subscription".into()))
}

/// Who is asking about subscriptions.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Bot,
    /// An administrator with the `admin` scope: every subscription.
    Admin,
    /// An administrator without it: those of the bots they own.
    Owner,
}

fn sub_who(conn: &Connection, ws: &str, actor: &str, admin: bool) -> Result<Who> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    if is_bot(conn, actor)? {
        Ok(Who::Bot)
    } else if administers(&role, admin) {
        Ok(Who::Admin)
    } else if is_admin_role(&role) {
        Ok(Who::Owner)
    } else {
        Err(StoreError::Forbidden(
            "only a bot or an admin manages subscriptions".into(),
        ))
    }
}

fn owns_bot(conn: &Connection, actor: &str, bot: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM bots WHERE id = ?1 AND owner = ?2)",
        [bot, actor],
        |r| r.get(0),
    )?)
}

/// The subscription, for whoever may list, switch off and delete it;
/// `not_found` for everyone else.
fn sub_for(conn: &Connection, ws: &str, actor: &str, admin: bool, id: &str) -> Result<SubRow> {
    let who = sub_who(conn, ws, actor, admin)?;
    let s = sub_by_id(conn, id)?;
    let reaches = s.workspace == ws
        && match who {
            Who::Bot => s.bot == actor,
            Who::Admin => true,
            Who::Owner => owns_bot(conn, actor, &s.bot)?,
        };
    if reaches {
        Ok(s)
    } else {
        Err(StoreError::NotFound("subscription".into()))
    }
}

/// [`sub_for`] for a change of the subscription itself: an admin who does
/// not own the bot may only list, switch off and delete.
fn sub_owned(conn: &Connection, ws: &str, actor: &str, admin: bool, id: &str) -> Result<SubRow> {
    let s = sub_for(conn, ws, actor, admin, id)?;
    if s.bot != actor && !owns_bot(conn, actor, &s.bot)? {
        return Err(StoreError::Forbidden(
            "only the bot's owner changes its subscription".into(),
        ));
    }
    Ok(s)
}

fn clean_events(events: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for e in events {
        if !SUB_EVENTS.contains(&e.as_str()) {
            return Err(bad("events holds an unknown event type"));
        }
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    if out.is_empty() {
        return Err(bad("events needs at least one event type"));
    }
    Ok(out)
}

/// Whether a live token of `bot` still carries the scope `event` needs (or
/// `admin`): a subscription whose scope was narrowed away stops hearing it.
pub(crate) fn bot_may_hear(conn: &Connection, bot: &str, event: &str) -> Result<bool> {
    let need = crate::auth::scopes::event_scope(event);
    // The app's own lifecycle (uninstall, revoked tokens) is told whatever its
    // tokens carry: they may be the very thing that ended.
    if need == "subscriptions" {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pats
           WHERE user = ?1 AND revoked = 0 AND (expires IS NULL OR expires > parla_now())
             AND (instr(' ' || scopes || ' ', ' ' || ?2 || ' ') > 0
                  OR instr(' ' || scopes || ' ', ' admin ') > 0))",
        params![bot, need],
        |r| r.get(0),
    )?)
}

pub(crate) fn enqueue_delivery(tx: &Tx, sub: &str, kind: &str, payload: &Value) -> Result<()> {
    let pending: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM sub_deliveries WHERE subscription = ?1",
        [sub],
        |r| r.get(0),
    )?;
    if pending >= MAX_QUEUE {
        tx.conn.execute(
            "UPDATE subscriptions SET dropped = dropped + 1 WHERE id = ?1",
            [sub],
        )?;
        return Ok(());
    }
    let id = new_id("d_");
    tx.conn.execute(
        "INSERT INTO sub_deliveries (id, subscription, kind, payload_json, created) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, sub, kind, payload.to_string(), i(tx.now)],
    )?;
    jobs::enqueue(
        tx.conn,
        KIND_SUB_DELIVERY,
        tx.now,
        &json!({ "id": id }),
        None,
    )?;
    tx.arm_job();
    Ok(())
}

/// Deletes a subscription that only stayed to say its app was uninstalled,
/// once nothing is left to send.
fn finish_closing(conn: &Connection, sub: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM subscriptions WHERE id = ?1 AND state = 'closing'
           AND NOT EXISTS (SELECT 1 FROM sub_deliveries WHERE subscription = ?1)",
        [sub],
    )?;
    Ok(())
}

/// Queues `app_uninstalled` for the subscriptions of `bot` that listen and
/// keeps them (state `closing`) until it is sent; call before removing the bot.
pub(crate) fn announce_uninstall(tx: &Tx, ws: &str, bot: &str) -> Result<()> {
    // Whatever was queued before the uninstall is dropped: after it, the app
    // gets the uninstall notice and nothing else.
    tx.conn.execute(
        "DELETE FROM sub_deliveries WHERE subscription IN (SELECT id FROM subscriptions WHERE bot = ?1)",
        [bot],
    )?;
    super::app_events::emit_to_bot(tx, ws, bot, "app_uninstalled", json!({ "app": bot }))?;
    tx.conn.execute(
        "UPDATE subscriptions SET state = 'closing'
         WHERE bot = ?1 AND state = 'active'
           AND EXISTS (SELECT 1 FROM sub_deliveries d WHERE d.subscription = subscriptions.id)",
        [bot],
    )?;
    Ok(())
}

/// A delivery ready to send.
#[derive(Clone, Debug)]
pub struct PendingDelivery {
    pub id: String,
    pub sub: SubRow,
    pub kind: String,
    pub payload: Value,
}

/// What the outcome of an attempt did to the subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    Done,
    Retry,
    Disabled,
}

// ---------------------------------------------------------------- automatic replies

pub(crate) fn contains_phrase(text_lc: &str, phrase_lc: &str) -> bool {
    if phrase_lc.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(p) = text_lc[from..].find(phrase_lc) {
        let start = from + p;
        let end = start + phrase_lc.len();
        let before = text_lc[..start].chars().next_back();
        let after = text_lc[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = start + text_lc[start..].chars().next().map_or(1, char::len_utf8);
        if from >= text_lc.len() {
            break;
        }
    }
    false
}

fn ensure_assistant(tx: &mut Tx, ws: &str) -> Result<String> {
    if let Some(id) = tx
        .conn
        .query_row(
            "SELECT user FROM auto_assistants WHERE workspace = ?1",
            [ws],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let mut last = StoreError::Conflict("handle".into());
    for handle in ["assistant", "parla-assistant", "parla-assistant-bot"] {
        let r = tx.conn.query_row(
            "SELECT 1 FROM users WHERE handle = ?1",
            [handle],
            |_| Ok(()),
        );
        if r.is_ok() {
            continue;
        }
        match ops::create_user(
            tx,
            NewUser {
                handle: handle.into(),
                email: None,
                display_name: "Assistant".into(),
                real_name: None,
                is_bot: true,
                org_role: "member".into(),
            },
        ) {
            Ok(user) => {
                ops::add_workspace_member(tx, ws, &user.id, "member")?;
                tx.conn.execute(
                    "INSERT INTO auto_assistants (workspace, user) VALUES (?1, ?2)",
                    [ws, &user.id],
                )?;
                return Ok(user.id);
            }
            Err(e @ StoreError::Conflict(_)) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// What runs around a post the server makes on its own account: the policy
/// check and the before hooks, then (after the commit) the after hooks.
pub trait PostGate: Send + Sync {
    /// `Err` drops the post.
    fn before(
        &self,
        ws: &str,
        conv: &str,
        user: &str,
        post: PostMessage,
    ) -> std::result::Result<PostMessage, String>;
    fn after(&self, ws: &str, conv: &str, user: &str, message: Message);
}

/// Replies to the message of a `message_posted` row when a rule matches.
fn auto_reply(
    tx: &mut Tx,
    row: &EventRow,
    gate: &dyn PostGate,
) -> Result<Option<(String, Message)>> {
    let (Some(conv), Some(ts)) = (row.conversation.as_deref(), row.payload["ts"].as_u64()) else {
        return Ok(None);
    };
    let ws = row.workspace.as_str();
    let m: Option<(Option<String>, String, String, Option<i64>)> = tx
        .conn
        .query_row(
            "SELECT author, kind, text, thread_root FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((Some(author), kind, text, root)) = m else {
        return Ok(None);
    };
    if kind != "user" || is_bot(tx.conn, &author)? {
        return Ok(None);
    }
    let lc = text.to_lowercase();
    let rules: Vec<(String, String)> = {
        let mut st = tx.conn.prepare_cached(
            "SELECT phrase_lc, reply FROM auto_replies WHERE workspace = ?1 ORDER BY created, id",
        )?;
        st.query_map([ws], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    let Some((_, reply)) = rules.iter().find(|(p, _)| contains_phrase(&lc, p)) else {
        return Ok(None);
    };
    let assistant = ensure_assistant(tx, ws)?;
    let root = root.map_or(ts, u);
    let post = PostMessage {
        thread_root: Some(root),
        ..PostMessage::text(reply)
    };
    // The same pipeline as a person's post: policy, before hooks, then the
    // ordinary write path (mentions, notifications, search), then the after
    // hooks (the caller runs them once this commits).
    let Ok(post) = gate.before(ws, conv, &assistant, post) else {
        return Ok(None);
    };
    // The assistant need not stay a member: it joins for the write only.
    let joined = tx.conn.execute(
        "INSERT OR IGNORE INTO conversation_members (conversation, user, joined) VALUES (?1, ?2, ?3)",
        params![conv, assistant, i(tx.now)],
    )? > 0;
    let perms = crate::policy::perms_for("member");
    let m = ops::post_message(tx, ws, &assistant, conv, post, &perms)?;
    if joined {
        tx.conn.execute(
            "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            params![conv, assistant],
        )?;
    }
    Ok(Some((assistant, m)))
}

/// Queues the rows that subscriptions asked for.
fn enqueue_deliveries(tx: &mut Tx, rows: &[EventRow]) -> Result<()> {
    let any: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE state = 'active')",
        [],
        |r| r.get(0),
    )?;
    if !any {
        return Ok(());
    }
    for row in rows {
        if !matches!(
            row.kind.as_str(),
            "message_posted" | "message_updated" | "message_deleted" | "reaction_changed"
        ) {
            continue;
        }
        let Some(conv) = row.conversation.as_deref() else {
            continue;
        };
        // The author of the message the row is about (the reactor for a
        // reaction) and whether a bot or a webhook wrote it.
        let (actor, by_bot): (Option<String>, bool) = match row.kind.as_str() {
            "reaction_changed" => {
                let who = row.payload["user"].as_str().map(str::to_owned);
                let bot = match &who {
                    Some(w) => is_bot(tx.conn, w)?,
                    None => false,
                };
                (who, bot)
            }
            "message_deleted" => (None, false),
            _ => {
                let m: Option<(Option<String>, String)> = tx
                    .conn
                    .query_row(
                        "SELECT author, kind FROM messages WHERE conversation = ?1 AND ts = ?2",
                        params![conv, i(row.payload["ts"].as_u64().unwrap_or(0))],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match m {
                    Some((author, kind)) => {
                        let bot = kind == "webhook"
                            || match &author {
                                Some(a) => is_bot(tx.conn, a)?,
                                None => false,
                            };
                        (author, bot)
                    }
                    None => (None, false),
                }
            }
        };
        if row.kind == "message_posted"
            && let Some(ts) = row.payload["ts"].as_u64()
        {
            super::app_events::from_post(tx, &row.workspace, conv, ts, actor.as_deref(), by_bot)?;
        }
        let subs: Vec<(String, String)> = {
            let mut st = tx.conn.prepare_cached(
                "SELECT s.id, s.bot FROM subscriptions s
                 JOIN conversation_members cm ON cm.conversation = ?1 AND cm.user = s.bot
                 WHERE s.workspace = ?2 AND s.state = 'active'
                   AND instr(' ' || s.events || ' ', ' ' || ?3 || ' ') > 0
                   AND (?4 = 0 OR s.include_bots = 1)",
            )?;
            st.query_map(params![conv, row.workspace, row.kind, by_bot], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<std::result::Result<_, _>>()?
        };
        for (sid, bot) in subs {
            if actor.as_deref() == Some(bot.as_str()) || !bot_may_hear(tx.conn, &bot, &row.kind)? {
                continue;
            }
            let payload = json!({
                "workspace": row.workspace, "seq": row.seq, "kind": row.kind,
                "conversation": conv, "payload": row.payload,
            });
            enqueue_delivery(tx, &sid, "event", &payload)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- the storage API

/// Removes a bot (the part of deleting it that needs no permission check).
pub(crate) fn remove_bot(t: &mut Tx, ws: &str, id: &str) -> Result<()> {
    t.conn
        .execute("UPDATE pats SET revoked = 1 WHERE user = ?1", [id])?;
    let had_commands = t
        .conn
        .execute("DELETE FROM commands WHERE bot = ?1", [id])?
        > 0;
    // A subscription waiting to deliver `app_uninstalled` stays until that
    // delivery is done or has run out of attempts.
    t.conn.execute(
        "DELETE FROM sub_deliveries WHERE subscription IN (SELECT id FROM subscriptions WHERE bot = ?1 AND state <> 'closing')",
        [id],
    )?;
    t.conn.execute(
        "DELETE FROM subscriptions WHERE bot = ?1 AND state <> 'closing'",
        [id],
    )?;
    t.conn
        .execute("DELETE FROM response_handles WHERE bot = ?1", [id])?;
    t.conn
        .execute("DELETE FROM link_domains WHERE bot = ?1", [id])?;
    t.conn
        .execute("UPDATE bots SET deleted = 1 WHERE id = ?1", [id])?;
    t.conn
        .execute("UPDATE users SET deactivated = 1 WHERE id = ?1", [id])?;
    super::flows::on_bot_removed(t, ws, id)?;
    admin::drop_from_workspace(t, ws, id)?;
    if had_commands {
        commands_changed(t, ws)?;
    }
    Ok(())
}

/// The record of a token of `bot`.
pub(crate) fn record_token(
    t: &mut Tx,
    name: &str,
    actor: &str,
    ws: &str,
    bot: &str,
    id: &str,
) -> Result<()> {
    t.record_admin(name, actor, Some(ws), ("token", id), &[("account", bot)])
}

/// The record of a subscription of `bot`: never its URL.
fn record_sub(t: &mut Tx, name: &str, actor: &str, ws: &str, bot: &str, id: &str) -> Result<()> {
    let target = ("subscription", id);
    t.record_admin(name, actor, Some(ws), target, &[("bot", bot)])
}

impl SqliteStorage {
    // ---- bots ----

    pub fn create_bot(
        &self,
        ws: &str,
        actor: &str,
        handle: &str,
        display_name: &str,
        description: &str,
        avatar_file: Option<&str>,
    ) -> Result<Committed<BotRow>> {
        self.write(|t| {
            if is_bot(t.conn, actor)? {
                return Err(StoreError::Forbidden("a bot cannot create bots".into()));
            }
            admin::require_policy(t.conn, ws, actor, "create_bots")?;
            if !super::people::valid_handle(handle) {
                return Err(bad("handle is 1 to 32 characters: a-z, 0-9, . _ -"));
            }
            check_text(display_name, "display_name", 1, 80)?;
            check_text(description, "description", 0, 300)?;
            let live: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM bots WHERE workspace = ?1 AND deleted = 0",
                [ws],
                |r| r.get(0),
            )?;
            if live >= MAX_BOTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_BOTS} bots")));
            }
            let user = ops::create_user(
                t,
                NewUser {
                    handle: handle.to_owned(),
                    email: None,
                    display_name: display_name.trim().to_owned(),
                    real_name: None,
                    is_bot: true,
                    org_role: "member".into(),
                },
            )?;
            ops::add_workspace_member(t, ws, &user.id, "member")?;
            t.conn.execute(
                "INSERT INTO bots (id, workspace, owner, description, avatar_file, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![user.id, ws, actor, description.trim(), avatar_file, i(t.now)],
            )?;
            super::access_logs::log_integration(
                t.conn, t.now, ws, actor, "bot_created", "bot", &user.id, display_name.trim(),
            )?;
            t.record_admin("bot.created", actor, Some(ws), ("bot", &user.id), &[])?;
            bot_row(t.conn, ws, &user.id)
        })
    }

    pub fn list_bots(&self, ws: &str, actor: &str, admin: bool) -> Result<Vec<BotRow>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            let mut st = c.prepare(
                "SELECT id FROM bots WHERE workspace = ?1 AND deleted = 0 AND (?3 OR owner = ?2) ORDER BY created, id",
            )?;
            let ids: Vec<String> = st
                .query_map(params![ws, actor, administers(&role, admin)], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            ids.iter().map(|id| bot_row(c, ws, id)).collect()
        })
    }

    pub fn get_bot(&self, ws: &str, actor: &str, admin: bool, id: &str) -> Result<BotRow> {
        self.read(|c| manage(c, ws, actor, admin, id))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn patch_bot(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        display_name: Option<&str>,
        description: Option<&str>,
        avatar_file: Option<Option<&str>>,
    ) -> Result<Committed<BotRow>> {
        self.write(|t| {
            let old = manage(t.conn, ws, actor, admin, id)?;
            if let Some(n) = display_name {
                check_text(n, "display_name", 1, 80)?;
                t.conn.execute(
                    "UPDATE users SET display_name = ?2 WHERE id = ?1",
                    [id, n.trim()],
                )?;
                t.emit(
                    ws,
                    None,
                    Audience::Workspace,
                    "member_updated",
                    json!({ "user": id }),
                )?;
            }
            if let Some(d) = description {
                check_text(d, "description", 0, 300)?;
                t.conn.execute(
                    "UPDATE bots SET description = ?2 WHERE id = ?1",
                    [id, d.trim()],
                )?;
            }
            if let Some(a) = avatar_file {
                t.conn.execute(
                    "UPDATE bots SET avatar_file = ?2 WHERE id = ?1",
                    params![id, a],
                )?;
            }
            let new = bot_row(t.conn, ws, id)?;
            if new.json() != old.json() {
                t.record_admin("bot.updated", actor, Some(ws), ("bot", id), &[])?;
            }
            Ok(new)
        })
    }

    /// Narrows the scopes of a bot at once: every live token and the
    /// integration keep only what `keep` names; a token left with nothing is
    /// revoked. Adding a scope is refused (it needs the install approval).
    /// Returns the ids of the revoked tokens.
    pub fn narrow_bot_scopes(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        keep: &[String],
    ) -> Result<Committed<Narrowed>> {
        self.write(|t| {
            manage(t.conn, ws, actor, admin, id)?;
            let n = narrow_scopes_of(t, id, keep)?;
            if n.changed {
                t.record_admin("bot.scopes_narrowed", actor, Some(ws), ("bot", id), &[])?;
            }
            Ok(n)
        })
    }

    /// Removes a bot: its tokens, commands and subscriptions go, it leaves
    /// every conversation and its member row is deactivated.
    pub fn delete_bot(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            manage(t.conn, ws, actor, admin, id)?;
            let name = ops::get_user(t.conn, id)
                .map(|u| u.display_name)
                .unwrap_or_default();
            super::access_logs::log_integration(
                t.conn,
                t.now,
                ws,
                actor,
                "bot_removed",
                "bot",
                id,
                &name,
            )?;
            t.record_admin("bot.deleted", actor, Some(ws), ("bot", id), &[])?;
            remove_bot(t, ws, id)
        })
    }

    /// An admin takes a bot over: they become its owner and it is active
    /// again. Its old tokens stay revoked and it leaves the private and
    /// direct conversations the new owner is not in.
    pub fn takeover_bot(&self, ws: &str, actor: &str, id: &str) -> Result<Committed<BotRow>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            if !is_admin_role(&role) {
                return Err(StoreError::Forbidden("only an admin takes a bot over".into()));
            }
            bot_row(t.conn, ws, id)?;
            t.conn
                .execute("UPDATE bots SET owner = ?2 WHERE id = ?1", [id, actor])?;
            t.record_admin("bot.taken_over", actor, Some(ws), ("bot", id), &[])?;
            t.conn
                .execute("UPDATE users SET deactivated = 0 WHERE id = ?1", [id])?;
            let convs: Vec<String> = {
                let mut st = t.conn.prepare(
                    "SELECT c.id FROM conversation_members cm JOIN conversations c ON c.id = cm.conversation
                     WHERE c.workspace = ?1 AND cm.user = ?2 AND c.kind <> 'channel'
                       AND NOT EXISTS (SELECT 1 FROM conversation_members m2 WHERE m2.conversation = c.id AND m2.user = ?3)",
                )?;
                st.query_map([ws, id, actor], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for c in &convs {
                t.conn.execute(
                    "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                    [c, id],
                )?;
                t.emit(
                    ws,
                    Some(c),
                    Audience::Conversation,
                    "conversation_updated",
                    json!({ "conversation": c }),
                )?;
            }
            t.emit(
                ws,
                None,
                Audience::Workspace,
                "member_updated",
                json!({ "user": id }),
            )?;
            bot_row(t.conn, ws, id)
        })
    }

    /// The live bots `owner` owns, in workspace `ws` when given (to close
    /// their sockets).
    pub fn bots_owned_by(&self, owner: &str, ws: Option<&str>) -> Result<Vec<String>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT id FROM bots WHERE owner = ?1 AND deleted = 0
                 AND (?2 IS NULL OR workspace = ?2)",
            )?;
            Ok(st
                .query_map(params![owner, ws], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_bot_token(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        name: &str,
        prefix: &str,
        hash: &str,
        scopes: &[String],
        expires: Option<u64>,
    ) -> Result<Committed<PatRow>> {
        self.write(|t| {
            own(t.conn, ws, actor, admin, bot)?;
            no_integration_bot(t.conn, bot)?;
            check_text(name, "name", 1, 100)?;
            let p = insert_pat(t, bot, name, prefix, hash, scopes, expires)?;
            record_token(t, "token.created", actor, ws, bot, &p.id)?;
            Ok(p)
        })
    }

    pub fn list_bot_tokens(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
    ) -> Result<Vec<PatRow>> {
        self.read(|c| {
            manage(c, ws, actor, admin, bot)?;
            let mut st = c.prepare(
                "SELECT id, name, prefix, scopes, expires, created, last_used FROM pats
                 WHERE user = ?1 AND revoked = 0 ORDER BY created, id",
            )?;
            Ok(st
                .query_map([bot], pat_row)?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Revokes one token of the bot.
    pub fn revoke_bot_token(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        tid: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            manage(t.conn, ws, actor, admin, bot)?;
            let n = t.conn.execute(
                "UPDATE pats SET revoked = 1 WHERE id = ?1 AND user = ?2 AND revoked = 0",
                [tid, bot],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("token".into()));
            }
            super::app_events::emit_to_bot(
                t,
                ws,
                bot,
                "tokens_revoked",
                json!({ "tokens": [tid] }),
            )?;
            record_token(t, "token.revoked", actor, ws, bot, tid)
        })
    }

    /// A new token with the old one's name and scopes; the old one stops working.
    #[allow(clippy::too_many_arguments)]
    pub fn rotate_bot_token(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        tid: &str,
        prefix: &str,
        hash: &str,
    ) -> Result<Committed<PatRow>> {
        self.write(|t| {
            own(t.conn, ws, actor, admin, bot)?;
            no_integration_bot(t.conn, bot)?;
            let old = t
                .conn
                .query_row(
                    "SELECT id, name, prefix, scopes, expires, created, last_used FROM pats
                     WHERE id = ?1 AND user = ?2 AND revoked = 0",
                    [tid, bot],
                    pat_row,
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("token".into()))?;
            t.conn
                .execute("UPDATE pats SET revoked = 1 WHERE id = ?1", [tid])?;
            super::access_logs::log_integration(
                t.conn,
                t.now,
                ws,
                actor,
                "bot_token_rotated",
                "bot",
                bot,
                &old.name,
            )?;
            record_token(t, "token.revoked", actor, ws, bot, tid)?;
            let p = insert_pat(t, bot, &old.name, prefix, hash, &old.scopes, old.expires)?;
            record_token(t, "token.created", actor, ws, bot, &p.id)?;
            Ok(p)
        })
    }

    /// The id of the public channel called `name` (case-insensitive), for `/join`.
    pub fn channel_by_name(&self, ws: &str, name: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT id FROM conversations WHERE workspace = ?1 AND kind = 'channel'
                   AND lower(name) = lower(?2)",
                [ws, name],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// The user of a handle in the workspace, for `/invite`.
    pub fn user_by_handle(&self, ws: &str, handle: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT u.id FROM users u JOIN memberships m ON m.user = u.id AND m.workspace = ?1
                 WHERE u.handle = ?2 AND u.deactivated = 0",
                [ws, handle],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    // ---- commands ----

    /// Registers a command. A bot registers for itself; the bot's owner, or an
    /// admin with the `admin` scope, names `bot`.
    #[allow(clippy::too_many_arguments)]
    pub fn register_command(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: Option<&str>,
        name: &str,
        description: &str,
        usage: &str,
    ) -> Result<Committed<CommandRow>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            let bot_id = if is_bot(t.conn, actor)? {
                if bot.is_some_and(|b| b != actor) {
                    return Err(StoreError::Forbidden("a bot registers its own commands".into()));
                }
                bot_row(t.conn, ws, actor)?;
                actor.to_owned()
            } else {
                let b = bot.ok_or_else(|| bad("name the bot the command belongs to"))?;
                let row = bot_row(t.conn, ws, b).map_err(|_| bad("no such bot"))?;
                if row.owner != actor && !administers(&role, admin) {
                    return Err(StoreError::Forbidden("you do not manage that bot".into()));
                }
                b.to_owned()
            };
            let name = name.trim().to_lowercase();
            if !valid_command_name(&name) {
                return Err(bad("name is 1 to 32 characters: a-z, 0-9, _ -"));
            }
            check_text(description, "description", 1, 200)?;
            check_text(usage, "usage", 0, 100)?;
            if BUILTINS.iter().any(|(n, _, _)| *n == name) {
                return Err(StoreError::Conflict("that is a built-in command".into()));
            }
            if command_row(t.conn, ws, &name)?.is_some() {
                return Err(StoreError::Conflict("that command already exists".into()));
            }
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM commands WHERE bot = ?1",
                [&bot_id],
                |r| r.get(0),
            )?;
            if n >= MAX_COMMANDS {
                return Err(StoreError::Conflict(format!("at most {MAX_COMMANDS} commands per bot")));
            }
            t.conn.execute(
                "INSERT INTO commands (workspace, name, bot, description, usage, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![ws, name, bot_id, description.trim(), usage.trim(), i(t.now)],
            )?;
            commands_changed(t, ws)?;
            Ok(command_row(t.conn, ws, &name)?.expect("just inserted"))
        })
    }

    pub fn delete_command(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        name: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            let name = name.trim().to_lowercase();
            let c = command_row(t.conn, ws, &name)?
                .ok_or_else(|| StoreError::NotFound("command".into()))?;
            let bot = c.bot.unwrap_or_default();
            if is_bot(t.conn, actor)? {
                if bot != actor {
                    return Err(StoreError::NotFound("command".into()));
                }
            } else {
                let owner: Option<String> = t
                    .conn
                    .query_row("SELECT owner FROM bots WHERE id = ?1", [&bot], |r| r.get(0))
                    .optional()?;
                if owner.as_deref() != Some(actor) && !administers(&role, admin) {
                    return Err(StoreError::Forbidden(
                        "you do not manage that command".into(),
                    ));
                }
            }
            t.conn.execute(
                "DELETE FROM commands WHERE workspace = ?1 AND name = ?2",
                [ws, &name],
            )?;
            commands_changed(t, ws)?;
            Ok(())
        })
    }

    /// Built-in commands and the workspace's, sorted by name.
    pub fn list_commands(&self, ws: &str, user: &str) -> Result<Vec<CommandRow>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let mut out: Vec<CommandRow> = BUILTINS
                .iter()
                .map(|(n, d, us)| CommandRow {
                    name: (*n).into(),
                    description: (*d).into(),
                    usage: (*us).into(),
                    bot: None,
                    created: 0,
                })
                .collect();
            let mut st = c.prepare(
                "SELECT name, description, usage, bot, created FROM commands WHERE workspace = ?1",
            )?;
            let rows = st.query_map([ws], |r| {
                Ok(CommandRow {
                    name: r.get(0)?,
                    description: r.get(1)?,
                    usage: r.get(2)?,
                    bot: r.get(3)?,
                    created: u(r.get(4)?),
                })
            })?;
            for r in rows {
                out.push(r?);
            }
            out.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(out)
        })
    }

    /// The bot that owns `name`, or `None` for a built-in or unknown name.
    pub fn command_bot(&self, ws: &str, name: &str) -> Result<Option<String>> {
        self.read(|c| Ok(command_row(c, ws, &name.to_lowercase())?.and_then(|r| r.bot)))
    }

    /// Creates the invocation of a bot command for `user` in `conv`.
    #[allow(clippy::too_many_arguments)]
    pub fn invoke_bot_command(
        &self,
        ws: &str,
        user: &str,
        name: &str,
        conv: &str,
        thread_ts: Option<u64>,
        text: &str,
        max_text: usize,
    ) -> Result<Committed<Invocation>> {
        self.write(|t| {
            if text.len() > max_text {
                return Err(StoreError::TooLarge("the command text is too large".into()));
            }
            ops::require_member(t.conn, ws, user, conv)?;
            let name = name.to_lowercase();
            let c = command_row(t.conn, ws, &name)?
                .ok_or_else(|| StoreError::NotFound("command".into()))?;
            let bot = c
                .bot
                .ok_or_else(|| StoreError::NotFound("command".into()))?;
            if let Some(root) = thread_ts {
                ops::get_message(t.conn, ws, user, conv, root)?;
            }
            let (handle, deadline) = new_handle(
                t,
                ws,
                &bot,
                "command",
                user,
                conv,
                thread_ts.unwrap_or(0),
                0,
            )?;
            let id = new_id("inv_");
            let data = json!({
                "type": "command_invoked", "invocation": id, "command": name, "text": text,
                "conversation": conv, "thread_ts": thread_ts, "user": user,
                "response": handle, "deadline": deadline,
            });
            Ok(Invocation {
                bot,
                data,
                deadline,
                id,
            })
        })
    }

    // ---- interactive controls ----

    /// A click on a control of a bot's message.
    #[allow(clippy::too_many_arguments)]
    pub fn click_action(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: u64,
        action_id: &str,
        value: Option<&str>,
        values: Option<&[String]>,
    ) -> Result<Committed<Invocation>> {
        self.write(|t| {
            if !valid_action_id(action_id) {
                return Err(StoreError::NotFound("action".into()));
            }
            ops::require_read(t.conn, ws, user, conv)?;
            type MsgRow = (Option<String>, String, String, Option<i64>, bool);
            let row: Option<MsgRow> = t
                .conn
                .query_row(
                    "SELECT author, kind, content_json, thread_root, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((author, kind, content_json, root, deleted)) = row else {
                return Err(StoreError::NotFound("message".into()));
            };
            if deleted {
                return Err(StoreError::NotFound("message".into()));
            }
            let content: Value = serde_json::from_str(&content_json).unwrap_or(Value::Null);
            let element = content["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|b| match b["type"].as_str() {
                    Some("actions") => b["elements"].as_array().cloned().unwrap_or_default(),
                    Some("section") if b["accessory"]["id"].is_string() => {
                        vec![b["accessory"].clone()]
                    }
                    _ => vec![],
                })
                .find(|e| e["id"] == action_id)
                .ok_or_else(|| StoreError::NotFound("action".into()))?;
            let bot = match (&author, kind.as_str()) {
                (Some(a), "user") if is_bot(t.conn, a)? => a.clone(),
                // A webhook has nobody to answer.
                _ => return Err(StoreError::InvalidRequest("unsupported:no bot".into())),
            };
            let (akind, avalue, avalues) =
                element_click(t.conn, ws, user, &element, value, values)?;
            let (handle, deadline) = new_handle(t, ws, &bot, "interaction", user, conv, root.map_or(0, u), ts)?;
            let id = new_id("int_");
            let mut action = json!({ "id": action_id, "kind": akind, "value": avalue });
            if let Some(v) = avalues {
                action["values"] = json!(v);
            }
            let data = json!({
                "type": "interaction", "interaction": id, "user": user, "conversation": conv,
                "message": { "ts": ts, "thread_root": root.map(u) },
                "action": action,
                "response": handle, "deadline": deadline,
            });
            Ok(Invocation { bot, data, deadline, id })
        })
    }

    /// Answers through a response handle.
    /// Where an answer through `handle` would land (the handle is not used up).
    pub fn response_target(&self, ws: &str, bot: &str, handle: &str) -> Result<ResponseTarget> {
        self.read(|c| {
            let h = load_handle(c, ws, bot, handle)?;
            Ok(ResponseTarget {
                conversation: h.conversation,
                thread_root: (h.thread_root != 0).then_some(h.thread_root),
                kind: h.kind,
                message_ts: h.message_ts,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn respond(
        &self,
        ws: &str,
        bot: &str,
        handle: &str,
        mode: &str,
        text: Option<String>,
        content: Option<Content>,
        perms: &Perms,
    ) -> Result<Committed<Responded>> {
        self.write(|t| {
            let h = load_handle(t.conn, ws, bot, handle)?;
            if h.expires <= t.now || h.uses_left <= 0 {
                return Err(StoreError::Gone("response handle".into()));
            }
            if !matches!(mode, "ephemeral" | "in_channel" | "update") {
                return Err(bad("mode is ephemeral, in_channel or update"));
            }
            if mode == "update" && h.kind != "interaction" {
                return Err(bad("update works on the handle of a click"));
            }
            let (content, plain) = normalize(content, text, t.limits)?;
            t.conn.execute(
                "UPDATE response_handles SET uses_left = uses_left - 1 WHERE hash = ?1",
                [&h.hash],
            )?;
            let root = (h.thread_root != 0).then_some(h.thread_root);
            if mode == "update" {
                let member: bool = t.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversation_members WHERE conversation = ?1 AND user = ?2)",
                    [&h.conversation, bot],
                    |r| r.get(0),
                )?;
                if !member {
                    return Err(StoreError::NotMember("conversation".into()));
                }
            }
            match mode {
                "ephemeral" => Ok(Responded::Ephemeral {
                    conversation: h.conversation,
                    thread_root: root,
                    user: h.user,
                    bot: bot.to_owned(),
                    text: plain,
                    content,
                }),
                "in_channel" => {
                    let post = PostMessage {
                        content: Some(content),
                        thread_root: root,
                        ..PostMessage::default()
                    };
                    // The invoker's presence is the authority: the app need not be
                    // a member, but the invoker must still be one.
                    let m = ops::post_message_via(
                        t,
                        ws,
                        bot,
                        &h.conversation,
                        post,
                        perms,
                        &Default::default(),
                        Some(&h.user),
                    )?;
                    Ok(Responded::Posted(m))
                }
                _ => {
                    let edit = EditMessage {
                        content: Some(content),
                        text: None,
                    };
                    let m = ops::edit_message(t, ws, bot, &h.conversation, h.message_ts, edit, perms)?;
                    Ok(Responded::Edited(m))
                }
            }
        })
    }

    // ---- subscriptions ----

    /// The bot a new subscription belongs to, after the checks that come
    /// before verifying the URL.
    pub fn subscription_bot(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: Option<&str>,
    ) -> Result<String> {
        self.read(|c| {
            let who = sub_who(c, ws, actor, admin)?;
            let id = match who {
                Who::Bot => {
                    if bot.is_some_and(|b| b != actor) {
                        return Err(StoreError::Forbidden("a bot subscribes for itself".into()));
                    }
                    actor.to_owned()
                }
                Who::Admin | Who::Owner => bot.ok_or_else(|| bad("name the bot"))?.to_owned(),
            };
            let b = bot_row(c, ws, &id).map_err(|_| bad("no such bot"))?;
            if who != Who::Bot && b.owner != actor {
                return Err(match who {
                    Who::Owner => bad("no such bot"),
                    _ => StoreError::Forbidden("only the bot's owner subscribes for it".into()),
                });
            }
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM subscriptions WHERE bot = ?1",
                [&id],
                |r| r.get(0),
            )?;
            if n >= MAX_SUBSCRIPTIONS {
                return Err(StoreError::Conflict(format!(
                    "at most {MAX_SUBSCRIPTIONS} subscriptions per bot"
                )));
            }
            Ok(id)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_subscription(
        &self,
        ws: &str,
        actor: &str,
        bot: &str,
        url: &str,
        events: &[String],
        secret: &str,
        include_bots: bool,
    ) -> Result<Committed<SubRow>> {
        let events = clean_events(events)?;
        self.write(|t| {
            let id = new_id("sub_");
            let stored = self.seal_sub_secret(&id, secret)?;
            t.conn.execute(
                "INSERT INTO subscriptions (id, workspace, bot, url, secret, events, created, include_bots) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, ws, bot, url, stored, events.join(" "), i(t.now), include_bots],
            )?;
            record_sub(t, "subscription.created", actor, ws, bot, &id)?;
            sub_by_id(t.conn, &id)
        })
    }

    pub fn list_subscriptions(&self, ws: &str, actor: &str, admin: bool) -> Result<Vec<SubRow>> {
        self.read(|c| {
            let who = sub_who(c, ws, actor, admin)?;
            let mut st = c.prepare(&format!(
                "SELECT {SUB_COLS} FROM subscriptions s WHERE s.workspace = ?1
                   AND (?3 OR s.bot = ?2 OR (?4 AND s.bot IN (SELECT id FROM bots WHERE owner = ?2)))
                 ORDER BY s.created, s.id"
            ))?;
            Ok(st
                .query_map(
                    params![ws, actor, who == Who::Admin, who == Who::Owner],
                    sub_map,
                )?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn get_subscription(&self, ws: &str, actor: &str, admin: bool, id: &str) -> Result<SubRow> {
        let mut s = self.read(|c| sub_for(c, ws, actor, admin, id))?;
        self.open_sub_secret(&mut s)?;
        Ok(s)
    }

    /// What to store for a signing secret: sealed when encryption is on, with
    /// the subscription id as associated data.
    fn seal_sub_secret(&self, id: &str, plain: &str) -> Result<String> {
        match self.active_sealer() {
            Some(s) => s.seal(SUB_SEAL, id, plain).map_err(StoreError::Internal),
            None => Ok(plain.to_owned()),
        }
    }

    /// Replaces the stored secret of `s` by its plaintext. A plaintext row
    /// is sealed on the spot when encryption is on.
    fn open_sub_secret(&self, s: &mut SubRow) -> Result<()> {
        if crate::crypt::Sealer::is_sealed(&s.secret) {
            let sealer = self.sealer.get().ok_or_else(|| {
                StoreError::Internal(
                    "a sealed secret needs the key (is encryption.master_key set?)".into(),
                )
            })?;
            s.secret = sealer
                .open(SUB_SEAL, &s.id, &s.secret)
                .map_err(StoreError::Internal)?;
        } else if self.active_sealer().is_some() {
            let sealed = self.seal_sub_secret(&s.id, &s.secret)?;
            let (id, old) = (s.id.clone(), s.secret.clone());
            self.write(|t| {
                t.conn.execute(
                    "UPDATE subscriptions SET secret = ?2 WHERE id = ?1 AND secret = ?3",
                    params![id, sealed, old],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn patch_subscription(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        events: Option<&[String]>,
        url: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<Committed<SubRow>> {
        let enable = enabled == Some(true);
        let disable = enabled == Some(false);
        self.write(|t| {
            // Switching a subscription off is open to every admin with the scope
            // (and to the bot itself); any other change is the owner's.
            let s = if disable && events.is_none() && url.is_none() {
                sub_for(t.conn, ws, actor, admin, id)?
            } else {
                sub_owned(t.conn, ws, actor, admin, id)?
            };
            if let Some(e) = events {
                let e = clean_events(e)?;
                t.conn.execute(
                    "UPDATE subscriptions SET events = ?2 WHERE id = ?1",
                    [id, &e.join(" ")],
                )?;
            }
            if let Some(u) = url {
                t.conn
                    .execute("UPDATE subscriptions SET url = ?2 WHERE id = ?1", [id, u])?;
            }
            if enable {
                t.conn.execute(
                    "UPDATE subscriptions SET state = 'active', failures = 0 WHERE id = ?1",
                    [&s.id],
                )?;
            }
            if disable {
                t.conn.execute(
                    "UPDATE subscriptions SET state = 'disabled' WHERE id = ?1",
                    [&s.id],
                )?;
                t.conn.execute(
                    "DELETE FROM sub_deliveries WHERE subscription = ?1",
                    [&s.id],
                )?;
            }
            let new = sub_by_id(t.conn, id)?;
            if (&new.url, &new.events, &new.state) != (&s.url, &s.events, &s.state) {
                record_sub(t, "subscription.changed", actor, ws, &s.bot, id)?;
            }
            Ok(new)
        })
    }

    pub fn delete_subscription(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let s = sub_for(t.conn, ws, actor, admin, id)?;
            t.conn
                .execute("DELETE FROM sub_deliveries WHERE subscription = ?1", [id])?;
            t.conn
                .execute("DELETE FROM subscriptions WHERE id = ?1", [id])?;
            record_sub(t, "subscription.deleted", actor, ws, &s.bot, id)
        })
    }

    pub fn rotate_subscription(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        secret: &str,
    ) -> Result<Committed<SubRow>> {
        self.write(|t| {
            let s = sub_owned(t.conn, ws, actor, admin, id)?;
            let stored = self.seal_sub_secret(id, secret)?;
            t.conn.execute(
                "UPDATE subscriptions SET secret = ?2 WHERE id = ?1",
                [id, stored.as_str()],
            )?;
            record_sub(t, "subscription.secret_rotated", actor, ws, &s.bot, id)?;
            sub_by_id(t.conn, id)
        })
    }

    /// Whether `bot` has an active subscription for `event`.
    pub fn has_listener(&self, bot: &str, event: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE bot = ?1 AND state = 'active'
                   AND instr(' ' || events || ' ', ' ' || ?2 || ' ') > 0)",
                params![bot, event],
                |r| r.get(0),
            )?)
        })
    }

    /// Queues an ephemeral payload (a command or a click) for the bot's
    /// subscriptions that want `event`.
    pub fn enqueue_for_bot(&self, ws: &str, bot: &str, event: &str, data: &Value) -> Result<()> {
        self.write(|t| {
            let subs: Vec<String> = {
                let mut st = t.conn.prepare(
                    "SELECT id FROM subscriptions WHERE bot = ?1 AND state = 'active'
                       AND instr(' ' || events || ' ', ' ' || ?2 || ' ') > 0",
                )?;
                st.query_map(params![bot, event], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            if !bot_may_hear(t.conn, bot, event)? {
                return Ok(());
            }
            for s in subs {
                enqueue_delivery(t, &s, "payload", &json!({ "workspace": ws, "data": data }))?;
            }
            Ok(())
        })
        .map(|_| ())
    }

    // ---- delivery ----

    /// The endpoint a bot registered for `interaction` (its first active
    /// subscription that wants it), with the secret in the clear.
    pub fn interaction_endpoint(&self, ws: &str, bot: &str) -> Result<Option<SubRow>> {
        let row = self.read(|c| {
            let id: Option<String> = c
                .query_row(
                    "SELECT id FROM subscriptions WHERE workspace = ?1 AND bot = ?2 AND state = 'active'
                       AND instr(' ' || events || ' ', ' interaction ') > 0
                     ORDER BY created, id LIMIT 1",
                    params![ws, bot],
                    |r| r.get(0),
                )
                .optional()?;
            id.map(|id| sub_by_id(c, &id)).transpose()
        })?;
        match row {
            Some(mut s) => {
                self.open_sub_secret(&mut s)?;
                Ok(Some(s))
            }
            None => Ok(None),
        }
    }

    /// The delivery of a job, with its subscription; `None` when it is gone
    /// or the subscription is not active.
    pub fn pending_delivery(&self, id: &str) -> Result<Option<PendingDelivery>> {
        let mut d = self.pending_delivery_raw(id)?;
        if let Some(d) = &mut d {
            self.open_sub_secret(&mut d.sub)?;
        }
        Ok(d)
    }

    fn pending_delivery_raw(&self, id: &str) -> Result<Option<PendingDelivery>> {
        self.read(|c| {
            let d: Option<(String, String, String)> = c
                .query_row(
                    "SELECT subscription, kind, payload_json FROM sub_deliveries WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((sid, kind, payload)) = d else {
                return Ok(None);
            };
            let sub = sub_by_id(c, &sid)?;
            if sub.state != "active" && sub.state != "closing" {
                return Ok(None);
            }
            let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
            if sub.state == "closing" && payload["data"]["type"] != "app_uninstalled" {
                return Ok(None);
            }
            Ok(Some(PendingDelivery {
                id: id.to_owned(),
                sub,
                kind,
                payload,
            }))
        })
    }

    /// Records an attempt. `reason` is a short code for a failure. `last`
    /// says the delivery has no attempts left.
    pub fn delivery_attempt(
        &self,
        id: &str,
        reason: Option<&str>,
        last: bool,
    ) -> Result<Committed<Attempt>> {
        self.write(|t| {
            let sid: Option<String> = t
                .conn
                .query_row(
                    "SELECT subscription FROM sub_deliveries WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(sid) = sid else {
                return Ok(Attempt::Done);
            };
            let Some(reason) = reason else {
                t.conn
                    .execute("DELETE FROM sub_deliveries WHERE id = ?1", [id])?;
                t.conn.execute(
                    "UPDATE subscriptions SET failures = 0 WHERE id = ?1",
                    [&sid],
                )?;
                finish_closing(t.conn, &sid)?;
                return Ok(Attempt::Done);
            };
            t.conn.execute(
                "UPDATE subscriptions SET failures = failures + 1 WHERE id = ?1",
                [&sid],
            )?;
            let sub = sub_by_id(t.conn, &sid)?;
            if sub.failures >= DISABLE_AFTER && sub.state == "active" {
                t.conn.execute(
                    "UPDATE subscriptions SET state = 'disabled' WHERE id = ?1",
                    [&sid],
                )?;
                t.conn
                    .execute("DELETE FROM sub_deliveries WHERE subscription = ?1", [&sid])?;
                let owner: Option<String> = t
                    .conn
                    .query_row("SELECT owner FROM bots WHERE id = ?1", [&sub.bot], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if let Some(owner) = owner {
                    t.emit(
                        &sub.workspace,
                        None,
                        Audience::User(owner),
                        "subscription_disabled",
                        json!({ "subscription": sid, "bot": sub.bot, "reason": reason }),
                    )?;
                }
                let (ws, bot) = (&sub.workspace, &sub.bot);
                record_sub(t, "subscription.changed", "system", ws, bot, &sid)?;
                return Ok(Attempt::Disabled);
            }
            if last {
                t.conn
                    .execute("DELETE FROM sub_deliveries WHERE id = ?1", [id])?;
                finish_closing(t.conn, &sid)?;
                return Ok(Attempt::Done);
            }
            Ok(Attempt::Retry)
        })
    }

    /// Work that follows a commit: automatic replies, then queueing the rows
    /// subscriptions asked for. Returns the events of replies, to publish,
    /// and whether a job was queued (the caller wakes the scheduler).
    pub fn after_commit(&self, rows: &[EventRow], gate: &dyn PostGate) -> (Vec<EventRow>, bool) {
        let mut armed = self.workflow_triggers(rows);
        if !rows.iter().any(|r| {
            matches!(
                r.kind.as_str(),
                "message_posted" | "message_updated" | "message_deleted" | "reaction_changed"
            )
        }) {
            return (vec![], armed);
        }
        let (has_rules, has_subs) = self
            .read(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM auto_replies),
                            EXISTS(SELECT 1 FROM subscriptions WHERE state = 'active')",
                    [],
                    |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
                )?)
            })
            .unwrap_or((false, false));
        let mut extra = vec![];
        if has_rules {
            for r in rows.iter().filter(|r| r.kind == "message_posted") {
                if let Ok(c) = self.write(|t| auto_reply(t, r, gate)) {
                    armed |= c.job_armed;
                    extra.extend(c.events);
                    if let (Some((user, m)), Some(conv)) = (c.value, r.conversation.as_deref()) {
                        gate.after(&r.workspace, conv, &user, m);
                    }
                }
            }
        }
        if has_subs {
            let mut all: Vec<EventRow> = rows.to_vec();
            all.extend(extra.iter().cloned());
            armed |= self
                .write(|t| enqueue_deliveries(t, &all))
                .is_ok_and(|c| c.job_armed);
        }
        (extra, armed)
    }

    // ---- automatic replies ----

    pub fn list_auto_replies(&self, ws: &str, user: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let mut st = c.prepare(
                "SELECT id, phrase, reply, created_by, created FROM auto_replies WHERE workspace = ?1 ORDER BY created, id",
            )?;
            let rows = st.query_map([ws], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "phrase": r.get::<_, String>(1)?,
                    "reply": r.get::<_, String>(2)?, "created_by": r.get::<_, String>(3)?,
                    "created": u(r.get(4)?),
                }))
            })?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    fn auto_reply_row(conn: &Connection, ws: &str, id: &str) -> Result<Value> {
        conn.query_row(
            "SELECT id, phrase, reply, created_by, created FROM auto_replies WHERE id = ?1 AND workspace = ?2",
            [id, ws],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "phrase": r.get::<_, String>(1)?,
                    "reply": r.get::<_, String>(2)?, "created_by": r.get::<_, String>(3)?,
                    "created": u(r.get(4)?),
                }))
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("auto reply".into()))
    }

    fn require_workspace_admin(conn: &Connection, ws: &str, user: &str) -> Result<()> {
        let role = ops::require_ws_member(conn, ws, user)?;
        if is_admin_role(&role) {
            Ok(())
        } else {
            Err(StoreError::Forbidden("only an admin may do that".into()))
        }
    }

    pub fn create_auto_reply(
        &self,
        ws: &str,
        actor: &str,
        phrase: &str,
        reply: &str,
    ) -> Result<Value> {
        self.write(|t| {
            Self::require_workspace_admin(t.conn, ws, actor)?;
            check_text(phrase, "phrase", 1, 100)?;
            check_text(reply, "reply", 1, 2000)?;
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM auto_replies WHERE workspace = ?1",
                [ws],
                |r| r.get(0),
            )?;
            if n >= MAX_AUTO_REPLIES {
                return Err(StoreError::TooLarge(format!("at most {MAX_AUTO_REPLIES} rules")));
            }
            let id = new_id("ar_");
            let lc = phrase.trim().to_lowercase();
            let r = t.conn.execute(
                "INSERT INTO auto_replies (id, workspace, phrase, phrase_lc, reply, created_by, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, ws, phrase.trim(), lc, reply, actor, i(t.now)],
            );
            match r {
                Err(e) if super::error::is_unique_violation(&e) => {
                    Err(StoreError::Conflict("that phrase already has a rule".into()))
                }
                other => {
                    other?;
                    Self::auto_reply_row(t.conn, ws, &id)
                }
            }
        })
        .map(|c| c.value)
    }

    pub fn patch_auto_reply(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        phrase: Option<&str>,
        reply: Option<&str>,
    ) -> Result<Value> {
        self.write(|t| {
            Self::require_workspace_admin(t.conn, ws, actor)?;
            Self::auto_reply_row(t.conn, ws, id)?;
            if let Some(p) = phrase {
                check_text(p, "phrase", 1, 100)?;
                let r = t.conn.execute(
                    "UPDATE auto_replies SET phrase = ?2, phrase_lc = ?3 WHERE id = ?1",
                    params![id, p.trim(), p.trim().to_lowercase()],
                );
                if let Err(e) = r {
                    return Err(if super::error::is_unique_violation(&e) {
                        StoreError::Conflict("that phrase already has a rule".into())
                    } else {
                        e.into()
                    });
                }
            }
            if let Some(r) = reply {
                check_text(r, "reply", 1, 2000)?;
                t.conn
                    .execute("UPDATE auto_replies SET reply = ?2 WHERE id = ?1", [id, r])?;
            }
            Self::auto_reply_row(t.conn, ws, id)
        })
        .map(|c| c.value)
    }

    pub fn delete_auto_reply(&self, ws: &str, actor: &str, id: &str) -> Result<()> {
        self.write(|t| {
            Self::require_workspace_admin(t.conn, ws, actor)?;
            let n = t.conn.execute(
                "DELETE FROM auto_replies WHERE id = ?1 AND workspace = ?2",
                [id, ws],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("auto reply".into()));
            }
            Ok(())
        })
        .map(|_| ())
    }
}

/// What a click or a view action on `element` means: the kind, the value and
/// the values, after checking them against the control's definition. A select
/// that loads its options from the bot (`options_query`) takes any value of at
/// most 200 characters.
pub(crate) fn element_click(
    conn: &Connection,
    ws: &str,
    user: &str,
    element: &Value,
    value: Option<&str>,
    values: Option<&[String]>,
) -> Result<(String, String, Option<Vec<String>>)> {
    let dynamic = element.get("options_query").is_some_and(|q| !q.is_null());
    match element["type"].as_str() {
        Some("select") if dynamic => {
            let v = value
                .filter(|v| !v.is_empty() && v.chars().count() <= 200)
                .ok_or_else(|| bad("a select needs a value of at most 200 characters"))?;
            if values.is_some() {
                return Err(bad("a select takes a value, not values"));
            }
            Ok(("select".to_owned(), v.to_owned(), None))
        }
        Some("multi_select") if dynamic => {
            let vs = values.ok_or_else(|| bad("a multi select needs values"))?;
            let max = element["max_selected"].as_u64().unwrap_or(100) as usize;
            let distinct = vs.iter().enumerate().all(|(i, x)| !vs[..i].contains(x));
            if value.is_some()
                || vs.len() > max
                || !distinct
                || vs.iter().any(|x| x.is_empty() || x.chars().count() > 200)
            {
                return Err(bad(
                    "values are distinct, at most max_selected, 1 to 200 characters",
                ));
            }
            Ok(("multi_select".to_owned(), String::new(), Some(vs.to_vec())))
        }
        Some(k) if crate::workflows::elements::is_new_kind(k) => {
            let is_member = |id: &str| ops::pickable_person(conn, ws, user, id);
            let conv_kind = |id: &str| ops::require_read(conn, ws, user, id).ok().map(|r| r.kind);
            let lk = crate::workflows::elements::Lookup {
                is_member: &is_member,
                conv_kind: &conv_kind,
            };
            let p = crate::workflows::elements::check_click(element, value, values, &lk)
                .map_err(|m| bad(&m))?;
            Ok((p.kind.to_owned(), p.value, p.values))
        }
        Some("select") => {
            let v = value.ok_or_else(|| bad("a select needs a value"))?;
            let ok = element["options"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|o| o["value"] == v);
            if !ok {
                return Err(bad("value is not one of the options"));
            }
            Ok(("select".to_owned(), v.to_owned(), None))
        }
        _ => Ok((
            "button".to_owned(),
            element["value"].as_str().unwrap_or_default().to_owned(),
            None,
        )),
    }
}

/// `old` without what `keep` does not name (the canonical order is kept).
pub(crate) fn narrowed(old: &str, keep: &[String]) -> Vec<String> {
    old.split_whitespace()
        .filter(|s| keep.iter().any(|k| k == s))
        .map(str::to_owned)
        .collect()
}

/// The tokens a narrowing touched.
#[derive(Default)]
pub struct Narrowed {
    /// Revoked for having nothing left.
    pub revoked: Vec<String>,
    /// Still live with fewer scopes: their open sockets must go too.
    pub narrowed: Vec<String>,
    /// Whether a token or the installation lost a scope.
    pub changed: bool,
}

impl Narrowed {
    /// Every token whose open sockets must close, and the code to close with.
    pub fn each(&self) -> impl Iterator<Item = (&String, u16)> {
        self.revoked
            .iter()
            .map(|t| (t, protocol::CLOSE_TOKEN_REVOKED))
            .chain(
                self.narrowed
                    .iter()
                    .map(|t| (t, protocol::CLOSE_GOING_AWAY)),
            )
    }
}

/// Narrows the live tokens and the installation of `bot` to `keep`; refuses a
/// scope none of them holds. Returns the tokens it revoked or narrowed.
pub(crate) fn narrow_scopes_of(tx: &Tx, bot: &str, keep: &[String]) -> Result<Narrowed> {
    let toks: Vec<(String, String)> = {
        let mut st = tx.conn.prepare(
            "SELECT id, scopes FROM pats WHERE user = ?1 AND revoked = 0 ORDER BY created, id",
        )?;
        st.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    let ints: Vec<(String, String)> = {
        let mut st = tx
            .conn
            .prepare("SELECT id, scopes FROM integrations WHERE bot = ?1")?;
        st.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    let held = |k: &String| {
        toks.iter()
            .chain(ints.iter())
            .any(|(_, sc)| sc.split_whitespace().any(|x| x == k))
    };
    if keep.iter().any(|k| !held(k)) {
        return Err(bad(
            "scopes can only be removed here; adding one needs a new install approval",
        ));
    }
    let mut out = Narrowed::default();
    for (id, sc) in toks {
        let n = narrowed(&sc, keep);
        if n.is_empty() {
            tx.conn
                .execute("UPDATE pats SET revoked = 1 WHERE id = ?1", [&id])?;
            out.revoked.push(id);
        } else if n.join(" ") != sc.split_whitespace().collect::<Vec<_>>().join(" ") {
            tx.conn.execute(
                "UPDATE pats SET scopes = ?2 WHERE id = ?1",
                [&id, &n.join(" ")],
            )?;
            out.narrowed.push(id);
        }
    }
    out.changed = !(out.revoked.is_empty() && out.narrowed.is_empty());
    for (id, sc) in ints {
        let left = narrowed(&sc, keep).join(" ");
        out.changed |= left != sc;
        tx.conn.execute(
            "UPDATE integrations SET scopes = ?2 WHERE id = ?1",
            [&id, &left],
        )?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::contains_phrase;

    #[test]
    fn phrases_match_whole() {
        assert!(contains_phrase(
            "what is the wifi password?",
            "wifi password"
        ));
        assert!(!contains_phrase("carparking", "parking"));
        assert!(!contains_phrase("helpful", "help"));
        assert!(contains_phrase("help", "help"));
        assert!(contains_phrase("x helpful help!", "help"));
    }
}
