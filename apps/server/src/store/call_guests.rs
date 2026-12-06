//! Guest links and guests (spec 8.6.7, protocol 9.5.2). A link stores only
//! the SHA-256 of its code; a guest only the SHA-256 of its socket secret.
//! Admission is a member's action; a waiting guest is denied by one job that
//! the scheduler sleeps until, not by a tick.

use parla_protocol::CallGuestLink;
use serde_json::json;

use super::calls::{CallRow, active_users, find};
use super::clock::new_id;
use super::convs;
use super::db::{Connection, OptionalExtension, params};
use super::error::{Result, StoreError};
use super::jobs;
use super::notify;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// How long a link lives, microseconds (the call ending ends it sooner).
pub const LINK_TTL_US: u64 = 86_400_000_000;
/// The most people one link lets in.
pub const LINK_MAX_USES: u32 = 10;
/// How long a guest waits before it is denied, microseconds.
pub const WAIT_US: u64 = 120_000_000;
/// Longest guest display name, characters (after trimming).
pub const MAX_NAME_CHARS: usize = 80;
/// The scheduler job that denies an unanswered guest.
pub const KIND_WAIT: &str = "call_guest";
/// How long failed code guesses lock an address out of one organisation's
/// guest entry, microseconds: the ten-minute window they are counted in.
pub const LOCKOUT_US: u64 = 600_000_000;
/// Usable guest links one call may have at once (not revoked, expired or
/// used up).
pub const MAX_LINKS_PER_CALL: u32 = 20;
/// Live guests one call may have at once (waiting or admitted).
pub const MAX_GUESTS_PER_CALL: u32 = 25;

/// Who may create a guest link in a workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestLinks {
    Off,
    Admins,
    Members,
}

/// The workspace's guest policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestPolicy {
    pub links: GuestLinks,
    /// Whether an admitted guest may share their screen.
    pub screen: bool,
}

impl GuestPolicy {
    pub(crate) fn of(conn: &Connection, ws: &str) -> Result<Self> {
        let s = super::admin::settings_value(conn, ws)?;
        let links = match s["call_guest_links"].as_str().unwrap_or("members") {
            "off" => GuestLinks::Off,
            "admins" => GuestLinks::Admins,
            _ => GuestLinks::Members,
        };
        Ok(Self {
            links,
            screen: s["call_guest_screen"].as_bool().unwrap_or(true),
        })
    }

    /// `403` naming `call_guest_links` when a member with `role` may not
    /// create links.
    pub(crate) fn may_create(&self, role: &str) -> Result<()> {
        let ok = match self.links {
            GuestLinks::Off => false,
            GuestLinks::Admins => convs::is_admin(role),
            GuestLinks::Members => true,
        };
        if ok {
            Ok(())
        } else {
            Err(StoreError::PolicyForbidden {
                policy: "call_guest_links",
                message: "This workspace does not let you create call guest links.".into(),
            })
        }
    }
}

/// A new link, with the one and only copy of its code.
#[derive(Clone)]
pub struct CreatedLink {
    pub id: String,
    pub code: String,
    pub expires: u64,
    pub max_uses: u32,
}

impl std::fmt::Debug for CreatedLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedLink")
            .field("id", &self.id)
            .field("code", &"<redacted>")
            .field("expires", &self.expires)
            .field("max_uses", &self.max_uses)
            .finish()
    }
}

/// A created guest, with the one and only copy of its secret.
#[derive(Clone)]
pub struct GuestJoin {
    pub guest_id: String,
    pub guest_secret: String,
    pub call: String,
    pub display_name: String,
    /// Admitted at once: a webinar link without a lobby (P 9.5.5).
    pub admitted: bool,
}

impl std::fmt::Debug for GuestJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestJoin")
            .field("guest_id", &self.guest_id)
            .field("guest_secret", &"<redacted>")
            .field("call", &self.call)
            .field("display_name", &self.display_name)
            .field("admitted", &self.admitted)
            .finish()
    }
}

/// What a webinar's guest link asks for (P 9.5.5); a meeting's links keep
/// their fixed uses and lobby.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinkOptions {
    pub max_uses: Option<u32>,
    pub lobby: Option<bool>,
}

/// A guest as its socket needs it.
#[derive(Clone, Debug)]
pub struct GuestRow {
    pub id: String,
    pub call: String,
    pub workspace: String,
    pub display_name: String,
    pub state: String,
}

/// A guest decision to announce.
#[derive(Clone, Debug)]
pub struct GuestNotice {
    pub call: String,
    pub guest: String,
}

/// A person as a guest sees them: a name and whether it is a guest.
#[derive(Clone, Debug)]
pub struct GuestName {
    pub user: String,
    pub display_name: String,
    pub guest: bool,
}

struct LinkRow {
    id: String,
    call: String,
    hash: String,
    expires: u64,
    uses: u32,
    max_uses: u32,
    revoked: bool,
    ended: bool,
    lobby: bool,
    creator: String,
}

fn not_found() -> StoreError {
    StoreError::NotFound("call".into())
}

fn no_guest() -> StoreError {
    StoreError::NotFound("guest".into())
}

/// The call `actor` is in now, or `NotFound` when it is unknown, ended or
/// invisible to them, `Forbidden` when they are in its conversation but not
/// in the call.
fn participant_call(conn: &Connection, ws: &str, actor: &str, call: &str) -> Result<CallRow> {
    ops::require_ws_member(conn, ws, actor)?;
    let row = find(conn, call)?.ok_or_else(not_found)?;
    if row.ended.is_some() || !ops::is_conv_member(conn, &row.conversation, actor)? {
        return Err(not_found());
    }
    if !active_users(conn, &row.id)?.iter().any(|u| u == actor) {
        return Err(StoreError::Forbidden("join the call first".into()));
    }
    Ok(row)
}

fn link_row(r: &super::db::Row) -> rusqlite::Result<LinkRow> {
    Ok(LinkRow {
        id: r.get(0)?,
        call: r.get(1)?,
        hash: r.get(2)?,
        expires: u(r.get(3)?),
        uses: r.get::<_, i64>(4)? as u32,
        max_uses: r.get::<_, i64>(5)? as u32,
        revoked: r.get::<_, i64>(6)? != 0,
        ended: r.get::<_, Option<i64>>(7)?.is_some(),
        lobby: r.get::<_, i64>(8)? != 0,
        creator: r.get(9)?,
    })
}

/// The link a code names, when it is usable now. The hash comparison is
/// constant time; an unknown code and a dead link look the same.
fn active_link(conn: &Connection, code_hash: &str, now: u64) -> Result<Option<LinkRow>> {
    let row = conn
        .query_row(
            "SELECT l.id, l.call, l.code_hash, l.expires, l.uses, l.max_uses, l.revoked, c.ended,
               l.lobby, l.creator
             FROM call_guest_links l JOIN calls c ON c.id = l.call
             WHERE l.code_hash = ?1",
            [code_hash],
            link_row,
        )
        .optional()?;
    Ok(row.filter(|l| {
        crate::auth::tokens::ct_eq_str(&l.hash, code_hash)
            && !l.revoked
            && !l.ended
            && l.expires > now
            && l.uses < l.max_uses
    }))
}

fn guest_state(conn: &Connection, call: &str, guest: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT state FROM call_guests WHERE id = ?1 AND call = ?2",
            params![guest, call],
            |r| r.get(0),
        )
        .optional()?)
}

/// One event to every person in the call now (not every member of its
/// conversation): a waiting guest is a call matter.
fn emit_guest_event(
    tx: &mut Tx,
    row: &CallRow,
    kind: &str,
    payload: serde_json::Value,
) -> Result<()> {
    // A webinar's guests are the stage's matter, not the audience's.
    for user in super::webinars::stage_members(tx.conn, row)? {
        tx.emit(
            &row.workspace,
            Some(&row.conversation),
            Audience::User(user),
            kind,
            payload.clone(),
        )?;
    }
    Ok(())
}

/// In a webinar, guest links and admissions are the hosts' (P 9.5.5).
fn require_host(conn: &Connection, row: &CallRow, actor: &str) -> Result<()> {
    if super::webinars::is_webinar(row)
        && super::webinars::role_of(conn, row, actor)? != parla_protocol::ROLE_HOST
    {
        return Err(StoreError::Forbidden(
            "only a host manages the guests of a webinar".into(),
        ));
    }
    Ok(())
}

fn wait_key(call: &str, guest: &str) -> String {
    format!("{KIND_WAIT}:{call}:{guest}")
}

// ---------------------------------------------------------------- links

pub(crate) fn create_link(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    call: &str,
    opts: LinkOptions,
    limits: super::webinars::WebinarLimits,
) -> Result<CreatedLink> {
    let row = participant_call(tx.conn, ws, user, call)?;
    require_host(tx.conn, &row, user)?;
    let webinar = super::webinars::is_webinar(&row);
    let (max_uses, lobby) = if webinar {
        let n = opts
            .max_uses
            .unwrap_or(super::webinars::DEFAULT_LINK_USES.min(limits.attendees));
        if n == 0 || n > limits.attendees {
            return Err(StoreError::Rejected {
                code: parla_protocol::ErrorCode::InvalidRequest,
                message: format!("max_uses is 1 to {}", limits.attendees),
                detail: json!({ "field": "max_uses" }),
            });
        }
        (n, opts.lobby.unwrap_or(false))
    } else {
        (LINK_MAX_USES, true)
    };
    let policy = GuestPolicy::of(tx.conn, ws)?;
    let role = ops::workspace_role(tx.conn, ws, user)?.unwrap_or_default();
    policy.may_create(&role)?;
    let live: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM call_guest_links
         WHERE call = ?1 AND revoked = 0 AND expires > ?2 AND uses < max_uses",
        params![row.id, i(tx.now)],
        |r| r.get(0),
    )?;
    if live >= i64::from(MAX_LINKS_PER_CALL) {
        return Err(StoreError::LimitReached {
            limit: "guest_links",
            message: format!(
                "a call has at most {MAX_LINKS_PER_CALL} usable guest links; revoke one first"
            ),
        });
    }
    let id = new_id("cgl_");
    let code = crate::auth::tokens::random_token(16);
    let expires = tx.now + LINK_TTL_US;
    tx.conn.execute(
        "INSERT INTO call_guest_links
         (id, call, code_hash, creator, created, expires, uses, max_uses, revoked, lobby)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, 0, ?8)",
        params![
            id,
            row.id,
            crate::auth::tokens::sha256_hex(&code),
            user,
            i(tx.now),
            i(expires),
            i64::from(max_uses),
            lobby
        ],
    )?;
    Ok(CreatedLink {
        id,
        code,
        expires,
        max_uses,
    })
}

pub(crate) fn list_links(
    conn: &Connection,
    ws: &str,
    user: &str,
    call: &str,
) -> Result<Vec<CallGuestLink>> {
    let row = participant_call(conn, ws, user, call)?;
    require_host(conn, &row, user)?;
    let mut st = conn.prepare_cached(
        "SELECT id, created, expires, uses, max_uses, revoked FROM call_guest_links
         WHERE call = ?1 ORDER BY created, id",
    )?;
    Ok(st
        .query_map([call], |r| {
            Ok(CallGuestLink {
                id: r.get(0)?,
                created: u(r.get(1)?),
                expires: u(r.get(2)?),
                uses: r.get::<_, i64>(3)? as u32,
                max_uses: r.get::<_, i64>(4)? as u32,
                revoked: r.get::<_, i64>(5)? != 0,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
}

/// The link a code names, when it is usable now: for the route's per-link
/// rate limit.
pub(crate) fn link_id(conn: &Connection, code_hash: &str, now: u64) -> Result<Option<String>> {
    Ok(active_link(conn, code_hash, now)?.map(|l| l.id))
}

pub(crate) fn revoke_link(tx: &mut Tx, ws: &str, user: &str, call: &str, link: &str) -> Result<()> {
    let row = participant_call(tx.conn, ws, user, call)?;
    require_host(tx.conn, &row, user)?;
    let n = tx.conn.execute(
        "UPDATE call_guest_links SET revoked = 1 WHERE id = ?1 AND call = ?2 AND revoked = 0",
        params![link, call],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound("guest link".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------- guests

pub(crate) fn create_guest(
    tx: &mut Tx,
    code_hash: &str,
    name: &str,
    limits: super::webinars::WebinarLimits,
) -> Result<GuestJoin> {
    let link = active_link(tx.conn, code_hash, tx.now)?
        .ok_or_else(|| StoreError::NotFound("guest link".into()))?;
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(StoreError::InvalidRequest(
            "a guest name is 1 to 80 characters".into(),
        ));
    }
    let crow = find(tx.conn, &link.call)?.ok_or_else(not_found)?;
    let webinar = super::webinars::is_webinar(&crow);
    let live: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM call_guests
         WHERE call = ?1 AND state IN ('waiting', 'admitted')",
        params![link.call],
        |r| r.get(0),
    )?;
    // A webinar's guests count toward its audience, not the 25 of a call.
    if webinar {
        super::webinars::require_audience_room(tx.conn, &link.call, limits)?;
    } else if live >= i64::from(MAX_GUESTS_PER_CALL) {
        return Err(StoreError::LimitReached {
            limit: "guests",
            message: format!("a call has at most {MAX_GUESTS_PER_CALL} guests at once"),
        });
    }
    // Re-checked in the write itself: two people with the last use.
    let n = tx.conn.execute(
        "UPDATE call_guest_links SET uses = uses + 1
         WHERE id = ?1 AND revoked = 0 AND expires > ?2 AND uses < max_uses",
        params![link.id, i(tx.now)],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound("guest link".into()));
    }
    let guest_id = new_id("cg_");
    let secret = crate::auth::tokens::random_token(32);
    let direct = webinar && !link.lobby;
    tx.conn.execute(
        "INSERT INTO call_guests
         (id, call, link, display_name, secret_hash, state, admitted_by, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            guest_id,
            link.call,
            link.id,
            name,
            crate::auth::tokens::sha256_hex(&secret),
            if direct { "admitted" } else { "waiting" },
            direct.then_some(link.creator.as_str()),
            i(tx.now)
        ],
    )?;
    let row = crow;
    if direct {
        // No lobby: straight into the audience, which only its numbers tell.
        tx.note_audience(&row.id);
        return Ok(GuestJoin {
            guest_id,
            guest_secret: secret,
            call: link.call,
            display_name: name.to_owned(),
            admitted: true,
        });
    }
    emit_guest_event(
        tx,
        &row,
        "call_guest_waiting",
        json!({ "call": link.call, "guest": guest_id, "display_name": name }),
    )?;
    jobs::arm(
        tx.conn,
        KIND_WAIT,
        tx.now + WAIT_US,
        &json!({ "call": link.call, "guest": guest_id }),
        &wait_key(&link.call, &guest_id),
    )?;
    tx.arm_job();
    Ok(GuestJoin {
        guest_id,
        guest_secret: secret,
        call: link.call,
        display_name: name.to_owned(),
        admitted: false,
    })
}

/// The guest a socket secret names, while its call is on.
/// The guest a socket secret names, while its call is on.
pub(crate) fn guest_state_of(conn: &Connection, guest: &str, call: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT g.state FROM call_guests g JOIN calls c ON c.id = g.call
             WHERE g.id = ?1 AND g.call = ?2 AND c.ended IS NULL",
            params![guest, call],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn guest_by_secret(conn: &Connection, secret_hash: &str) -> Result<Option<GuestRow>> {
    let row = conn
        .query_row(
            "SELECT g.id, g.call, c.workspace, g.display_name, g.state, g.secret_hash
             FROM call_guests g JOIN calls c ON c.id = g.call
             WHERE g.secret_hash = ?1 AND c.ended IS NULL",
            [secret_hash],
            |r| {
                Ok((
                    GuestRow {
                        id: r.get(0)?,
                        call: r.get(1)?,
                        workspace: r.get(2)?,
                        display_name: r.get(3)?,
                        state: r.get(4)?,
                    },
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;
    Ok(row
        .filter(|(_, hash)| crate::auth::tokens::ct_eq_str(hash, secret_hash))
        .map(|(g, _)| g))
}

pub(crate) fn admit(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    call: &str,
    guest: &str,
    limits: super::webinars::WebinarLimits,
) -> Result<GuestNotice> {
    let row = participant_call(tx.conn, ws, actor, call)?;
    require_host(tx.conn, &row, actor)?;
    if guest_state(tx.conn, call, guest)?.as_deref() != Some("waiting") {
        return Err(no_guest());
    }
    if super::webinars::is_webinar(&row) {
        super::webinars::require_audience_room(tx.conn, call, limits)?;
        tx.note_audience(call);
    }
    let n = tx.conn.execute(
        "UPDATE call_guests SET state = 'admitted', admitted_by = ?3
         WHERE id = ?1 AND call = ?2 AND state = 'waiting'",
        params![guest, call, actor],
    )?;
    if n == 0 {
        return Err(no_guest());
    }
    jobs::disarm(tx.conn, &wait_key(call, guest))?;
    emit_guest_event(
        tx,
        &row,
        "call_guest_admitted",
        json!({ "call": call, "guest": guest }),
    )?;
    Ok(GuestNotice {
        call: call.to_owned(),
        guest: guest.to_owned(),
    })
}

pub(crate) fn deny(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    call: &str,
    guest: &str,
) -> Result<GuestNotice> {
    let row = participant_call(tx.conn, ws, actor, call)?;
    require_host(tx.conn, &row, actor)?;
    if guest_state(tx.conn, call, guest)?.as_deref() != Some("waiting") {
        return Err(no_guest());
    }
    let n = tx.conn.execute(
        "UPDATE call_guests SET state = 'denied', admitted_by = ?3
         WHERE id = ?1 AND call = ?2 AND state = 'waiting'",
        params![guest, call, actor],
    )?;
    if n == 0 {
        return Err(no_guest());
    }
    jobs::disarm(tx.conn, &wait_key(call, guest))?;
    emit_guest_event(
        tx,
        &row,
        "call_guest_left",
        json!({ "call": call, "guest": guest }),
    )?;
    Ok(GuestNotice {
        call: call.to_owned(),
        guest: guest.to_owned(),
    })
}

pub(crate) fn remove(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    call: &str,
    guest: &str,
) -> Result<GuestNotice> {
    let row = participant_call(tx.conn, ws, actor, call)?;
    require_host(tx.conn, &row, actor)?;
    if !matches!(
        guest_state(tx.conn, call, guest)?.as_deref(),
        Some("waiting" | "admitted")
    ) {
        return Err(no_guest());
    }
    if super::webinars::is_webinar(&row) {
        tx.note_audience(call);
    }
    let n = tx.conn.execute(
        "UPDATE call_guests SET state = 'removed', admitted_by = ?3
         WHERE id = ?1 AND call = ?2 AND state IN ('waiting', 'admitted')",
        params![guest, call, actor],
    )?;
    if n == 0 {
        return Err(no_guest());
    }
    jobs::disarm(tx.conn, &wait_key(call, guest))?;
    emit_guest_event(
        tx,
        &row,
        "call_guest_left",
        json!({ "call": call, "guest": guest }),
    )?;
    Ok(GuestNotice {
        call: call.to_owned(),
        guest: guest.to_owned(),
    })
}

/// The two-minute deadline of one waiting guest.
pub(crate) fn expire_waiting(tx: &mut Tx, call: &str, guest: &str) -> Result<Option<GuestNotice>> {
    let Some(row) = find(tx.conn, call)? else {
        return Ok(None);
    };
    if row.ended.is_some() {
        return Ok(None);
    }
    let n = tx.conn.execute(
        "UPDATE call_guests SET state = 'denied'
         WHERE id = ?1 AND call = ?2 AND state = 'waiting'",
        params![guest, call],
    )?;
    if n == 0 {
        return Ok(None);
    }
    emit_guest_event(
        tx,
        &row,
        "call_guest_left",
        json!({ "call": call, "guest": guest }),
    )?;
    Ok(Some(GuestNotice {
        call: call.to_owned(),
        guest: guest.to_owned(),
    }))
}

/// The relay's departure rule for a guest's media: they left the call.
pub(crate) fn media_left(tx: &mut Tx, guest: &str, call: &str) -> Result<Option<GuestNotice>> {
    let Some(row) = find(tx.conn, call)? else {
        return Ok(None);
    };
    if row.ended.is_some() {
        return Ok(None);
    }
    let n = tx.conn.execute(
        "UPDATE call_guests SET state = 'left'
         WHERE id = ?1 AND call = ?2 AND state = 'admitted'",
        params![guest, call],
    )?;
    if n == 0 {
        return Ok(None);
    }
    if super::webinars::is_webinar(&row) {
        tx.note_audience(call);
    }
    emit_guest_event(
        tx,
        &row,
        "call_guest_left",
        json!({ "call": call, "guest": guest }),
    )?;
    Ok(Some(GuestNotice {
        call: call.to_owned(),
        guest: guest.to_owned(),
    }))
}

/// Whether `guest` is admitted to a call that has not ended: what the relay
/// asks before opening the media of `guest:<id>`.
pub(crate) fn is_admitted(conn: &Connection, guest: &str, call: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_guests g JOIN calls c ON c.id = g.call
         WHERE g.id = ?1 AND g.call = ?2 AND g.state = 'admitted' AND c.ended IS NULL)",
        params![guest, call],
        |r| r.get(0),
    )?)
}

/// The guests of a call who are in it now.
pub(crate) fn admitted_ids(conn: &Connection, call: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT id FROM call_guests WHERE call = ?1 AND state = 'admitted' ORDER BY created, id",
    )?;
    Ok(st
        .query_map([call], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Everyone a guest may see: the call's people and its admitted guests, by
/// display name only.
pub(crate) fn participants(conn: &Connection, call: &str) -> Result<Vec<GuestName>> {
    let Some(row) = find(conn, call)? else {
        return Ok(vec![]);
    };
    if super::webinars::is_webinar(&row) {
        // A webinar's guests see the stage only (P 9.5.5).
        let mut out: Vec<GuestName> = super::webinars::stage_members(conn, &row)?
            .into_iter()
            .map(|user| GuestName {
                display_name: notify::display(conn, &user),
                user,
                guest: false,
            })
            .collect();
        for g in super::webinars::stage_guests(conn, call)? {
            let name: String = conn.query_row(
                "SELECT display_name FROM call_guests WHERE id = ?1",
                [g.trim_start_matches("guest:")],
                |r| r.get(0),
            )?;
            out.push(GuestName {
                user: g,
                display_name: name,
                guest: true,
            });
        }
        return Ok(out);
    }
    let mut out: Vec<GuestName> = active_users(conn, call)?
        .into_iter()
        .map(|user| GuestName {
            display_name: notify::display(conn, &user),
            user,
            guest: false,
        })
        .collect();
    let mut st = conn.prepare_cached(
        "SELECT id, display_name FROM call_guests
         WHERE call = ?1 AND state = 'admitted' ORDER BY created, id",
    )?;
    for r in st.query_map([call], |r| {
        Ok(GuestName {
            user: format!("guest:{}", r.get::<_, String>(0)?),
            display_name: r.get(1)?,
            guest: true,
        })
    })? {
        out.push(r?);
    }
    Ok(out)
}

/// The call is ending: waiting and admitted guests are ended and their
/// deadlines go. The stored state makes the socket and the media agree.
pub(crate) fn on_call_ending(tx: &mut Tx, call: &str) -> Result<()> {
    tx.conn.execute(
        "UPDATE call_guests SET state = 'ended'
         WHERE call = ?1 AND state IN ('waiting', 'admitted')",
        [call],
    )?;
    jobs::disarm_prefix(tx.conn, &format!("{KIND_WAIT}:{call}:"))?;
    Ok(())
}

pub(crate) fn on_conversation_deleting(tx: &mut Tx, conv: &str) -> Result<()> {
    for t in ["call_guests", "call_guest_links"] {
        tx.conn.execute(
            &format!(
                "DELETE FROM {t} WHERE call IN (SELECT id FROM calls WHERE conversation = ?1)"
            ),
            [conv],
        )?;
    }
    Ok(())
}

impl SqliteStorage {
    pub fn create_call_guest_link(
        &self,
        ws: &str,
        user: &str,
        call: &str,
        opts: LinkOptions,
        limits: super::webinars::WebinarLimits,
    ) -> Result<Committed<CreatedLink>> {
        self.write(|t| create_link(t, ws, user, call, opts, limits))
    }

    pub fn call_guest_links(&self, ws: &str, user: &str, call: &str) -> Result<Vec<CallGuestLink>> {
        self.read(|c| list_links(c, ws, user, call))
    }

    /// The usable link a code names, for the route's per-link rate limit.
    pub fn call_guest_link_id(&self, code_hash: &str) -> Result<Option<String>> {
        let now = self.now_us();
        self.read(move |c| link_id(c, code_hash, now))
    }

    pub fn revoke_call_guest_link(
        &self,
        ws: &str,
        user: &str,
        call: &str,
        link: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| revoke_link(t, ws, user, call, link))
    }

    pub fn create_call_guest(
        &self,
        code_hash: &str,
        display_name: &str,
        limits: super::webinars::WebinarLimits,
    ) -> Result<Committed<GuestJoin>> {
        self.write(|t| create_guest(t, code_hash, display_name, limits))
    }

    /// The guest a socket secret names.
    pub fn call_guest_by_secret(&self, secret_hash: &str) -> Result<Option<GuestRow>> {
        self.read(|c| guest_by_secret(c, secret_hash))
    }

    /// A guest's state now, read after its socket registered.
    pub fn call_guest_state(&self, guest: &str, call: &str) -> Result<Option<String>> {
        self.read(|c| guest_state_of(c, guest, call))
    }

    pub fn admit_call_guest(
        &self,
        ws: &str,
        actor: &str,
        call: &str,
        guest: &str,
        limits: super::webinars::WebinarLimits,
    ) -> Result<Committed<GuestNotice>> {
        self.write(|t| admit(t, ws, actor, call, guest, limits))
    }

    pub fn deny_call_guest(
        &self,
        ws: &str,
        actor: &str,
        call: &str,
        guest: &str,
    ) -> Result<Committed<GuestNotice>> {
        self.write(|t| deny(t, ws, actor, call, guest))
    }

    pub fn remove_call_guest(
        &self,
        ws: &str,
        actor: &str,
        call: &str,
        guest: &str,
    ) -> Result<Committed<GuestNotice>> {
        self.write(|t| remove(t, ws, actor, call, guest))
    }

    /// The wait deadline job: `Some` when the guest was still waiting.
    pub fn expire_waiting_guest(
        &self,
        call: &str,
        guest: &str,
    ) -> Result<Committed<Option<GuestNotice>>> {
        self.write(|t| expire_waiting(t, call, guest))
    }

    /// The relay's departure rule for a guest.
    pub fn call_guest_media_left(
        &self,
        guest: &str,
        call: &str,
    ) -> Result<Committed<Option<GuestNotice>>> {
        self.write(|t| media_left(t, guest, call))
    }

    /// The admitted guests of a call, for the relay's participant sync.
    pub fn call_guest_ids(&self, call: &str) -> Result<Vec<String>> {
        self.read(|c| admitted_ids(c, call))
    }

    /// The people a guest socket lists.
    pub fn call_guest_participants(&self, call: &str) -> Result<Vec<GuestName>> {
        self.read(|c| participants(c, call))
    }

    /// The workspace's guest policy.
    pub fn call_guest_policy(&self, ws: &str) -> Result<GuestPolicy> {
        self.read(|c| GuestPolicy::of(c, ws))
    }
}
