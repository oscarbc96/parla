//! Webinars (P 9.5.5): a call of a channel with a stage and an audience.
//! The stage is the people with a row in `call_roles` (`host` or
//! `panelist`); everyone else in the call is an attendee. Attendees are
//! participants like any other in `call_participants` (and guests in
//! `call_guests`), but the `Call` object shows the stage only and counts the
//! audience. Questions and their votes are stored and go with the call.

use std::collections::BTreeMap;

use protocol::{
    CallAttendee, CallQuestion, ErrorCode, Page, ROLE_ATTENDEE, ROLE_HOST, ROLE_PANELIST,
    StartWebinar, Webinar,
};
use serde_json::json;

use super::calls::{CallRow, active_users, find};
use super::clock::new_id;
use super::convs;
use super::db::{Connection, OptionalExtension, params};
use super::error::{Result, StoreError};
use super::notify;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// People `webinar.panelists` and `webinar.hosts` name, at most.
pub const MAX_PANELISTS: usize = 49;
pub const MAX_HOSTS: usize = 9;
/// Questions one call takes.
pub const MAX_QUESTIONS: i64 = 200;
/// Longest question, characters after trimming.
pub const MAX_QUESTION_CHARS: usize = 500;
/// Uses of a webinar guest link when the body names none.
pub const DEFAULT_LINK_USES: u32 = 100;
/// Attendees of one webinar at most, whatever the configuration says.
pub const HARD_ATTENDEES: u32 = 900;

/// The sizes a webinar is held to: the stage is the relay's call limit
/// (`media.max_people`), the audience `media.webinar_attendees`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebinarLimits {
    pub stage: u32,
    pub attendees: u32,
}

impl Default for WebinarLimits {
    fn default() -> Self {
        Self {
            stage: 50,
            attendees: 500,
        }
    }
}

fn rejected(code: ErrorCode, message: &str, detail: serde_json::Value) -> StoreError {
    StoreError::Rejected {
        code,
        message: message.to_owned(),
        detail,
    }
}

fn field(name: &str, message: &str) -> StoreError {
    rejected(ErrorCode::InvalidRequest, message, json!({ "field": name }))
}

fn reason(reason: &str, message: &str) -> StoreError {
    rejected(ErrorCode::Conflict, message, json!({ "reason": reason }))
}

/// `403` for an attendee who set more than a hand.
pub(crate) fn attendee_only_hand() -> StoreError {
    rejected(
        ErrorCode::Forbidden,
        "An attendee may only raise or lower a hand.",
        json!({ "role": ROLE_ATTENDEE }),
    )
}

pub(crate) fn is_webinar(row: &CallRow) -> bool {
    row.kind == protocol::CALL_KIND_WEBINAR
}

/// The stage role of `who` (a user id or `guest:<id>`), when they have one.
pub(crate) fn stage_role(conn: &Connection, call: &str, who: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT role FROM call_roles WHERE call = ?1 AND user = ?2",
            params![call, who],
            |r| r.get(0),
        )
        .optional()?)
}

/// The role of `who` in the call: `panelist` for everyone in a meeting.
pub(crate) fn role_of(conn: &Connection, row: &CallRow, who: &str) -> Result<String> {
    if !is_webinar(row) {
        return Ok(ROLE_PANELIST.to_owned());
    }
    Ok(stage_role(conn, &row.id, who)?.unwrap_or_else(|| ROLE_ATTENDEE.to_owned()))
}

/// Whether `who` is on the stage (always, in a meeting).
pub(crate) fn on_stage(conn: &Connection, row: &CallRow, who: &str) -> Result<bool> {
    Ok(!is_webinar(row) || stage_role(conn, &row.id, who)?.is_some())
}

/// The stage roles of a webinar.
pub(crate) fn roles(conn: &Connection, call: &str) -> Result<BTreeMap<String, String>> {
    let mut st = conn.prepare_cached("SELECT user, role FROM call_roles WHERE call = ?1")?;
    let rows = st.query_map([call], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// The members on the stage now, in join order.
pub(crate) fn stage_members(conn: &Connection, row: &CallRow) -> Result<Vec<String>> {
    if !is_webinar(row) {
        return active_users(conn, &row.id);
    }
    let mut st = conn.prepare_cached(
        "SELECT p.user FROM call_participants p
         WHERE p.call = ?1 AND p.left IS NULL
           AND EXISTS (SELECT 1 FROM call_roles r WHERE r.call = p.call AND r.user = p.user)
         ORDER BY p.joined, p.user",
    )?;
    Ok(st
        .query_map([&row.id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Admitted guests of the call, as `guest:<id>`, on the stage or not.
fn guests_where(conn: &Connection, call: &str, stage: bool) -> Result<Vec<String>> {
    let sql = format!(
        "SELECT g.id FROM call_guests g
         WHERE g.call = ?1 AND g.state = 'admitted'
           AND {} EXISTS (SELECT 1 FROM call_roles r WHERE r.call = g.call AND r.user = 'guest:' || g.id)
         ORDER BY g.created, g.id",
        if stage { "" } else { "NOT" }
    );
    let mut st = conn.prepare_cached(&sql)?;
    Ok(st
        .query_map([call], |r| Ok(format!("guest:{}", r.get::<_, String>(0)?)))?
        .collect::<std::result::Result<_, _>>()?)
}

/// The admitted guests on a webinar's stage.
pub(crate) fn stage_guests(conn: &Connection, call: &str) -> Result<Vec<String>> {
    guests_where(conn, call, true)
}

/// Attendees in the call now (members and guests) and their raised hands.
pub(crate) fn counts(conn: &Connection, call: &str) -> Result<(u32, u32)> {
    let (m, mh): (i64, i64) = conn.query_row(
        "SELECT CAST(COUNT(*) AS BIGINT), CAST(COALESCE(SUM(p.hand), 0) AS BIGINT)
         FROM call_participants p
         WHERE p.call = ?1 AND p.left IS NULL
           AND NOT EXISTS (SELECT 1 FROM call_roles r WHERE r.call = p.call AND r.user = p.user)",
        [call],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (g, gh): (i64, i64) = conn.query_row(
        "SELECT CAST(COUNT(*) AS BIGINT), CAST(COALESCE(SUM(g.hand), 0) AS BIGINT)
         FROM call_guests g
         WHERE g.call = ?1 AND g.state = 'admitted'
           AND NOT EXISTS (SELECT 1 FROM call_roles r WHERE r.call = g.call AND r.user = 'guest:' || g.id)",
        [call],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(((m + g) as u32, (mh + gh) as u32))
}

/// People on the stage now, members and guests.
fn stage_count(conn: &Connection, row: &CallRow) -> Result<u32> {
    Ok((stage_members(conn, row)?.len() + stage_guests(conn, &row.id)?.len()) as u32)
}

/// `409` with `detail.limit` `attendees` when the audience is full.
pub(crate) fn require_audience_room(
    conn: &Connection,
    call: &str,
    limits: WebinarLimits,
) -> Result<()> {
    if counts(conn, call)?.0 >= limits.attendees.min(HARD_ATTENDEES) {
        return Err(StoreError::LimitReached {
            limit: "attendees",
            message: format!(
                "this webinar has as many attendees as it takes ({})",
                limits.attendees
            ),
        });
    }
    Ok(())
}

/// `Call.webinar`.
pub(crate) fn summary(conn: &Connection, row: &CallRow) -> Result<Webinar> {
    let (attendees, hands) = counts(conn, &row.id)?;
    Ok(Webinar {
        roles: roles(conn, &row.id)?,
        attendees,
        hands,
        qa: row.qa,
    })
}

/// Everyone in a call now, split into the stage and the audience. Guests
/// are `guest:<id>`. In a meeting everyone is on the stage.
#[derive(Clone, Debug, Default)]
pub struct CallPeople {
    pub stage: Vec<String>,
    pub audience: Vec<String>,
}

impl CallPeople {
    /// Everyone, the stage first.
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.stage.iter().chain(&self.audience)
    }
}

pub(crate) fn people(conn: &Connection, row: &CallRow) -> Result<CallPeople> {
    if !is_webinar(row) {
        let mut stage = active_users(conn, &row.id)?;
        stage.extend(
            super::call_guests::admitted_ids(conn, &row.id)?
                .into_iter()
                .map(|g| format!("guest:{g}")),
        );
        return Ok(CallPeople {
            stage,
            audience: vec![],
        });
    }
    let roles = roles(conn, &row.id)?;
    let mut out = CallPeople::default();
    for u in active_users(conn, &row.id)? {
        if roles.contains_key(&u) {
            out.stage.push(u);
        } else {
            out.audience.push(u);
        }
    }
    out.stage.extend(stage_guests(conn, &row.id)?);
    out.audience.extend(guests_where(conn, &row.id, false)?);
    Ok(out)
}

/// What the start body asks for, checked.
#[derive(Clone, Debug)]
pub(crate) struct WebinarStart {
    pub hosts: Vec<String>,
    pub panelists: Vec<String>,
    pub qa: bool,
}

impl WebinarStart {
    /// The people named, hosts first.
    pub fn named(&self) -> impl Iterator<Item = &String> {
        self.hosts.iter().chain(&self.panelists)
    }
}

/// Who may start a webinar in a workspace (`call_webinars`).
fn may_start(conn: &Connection, ws: &str, user: &str, conv: &str) -> Result<bool> {
    let s = super::admin::settings_value(conn, ws)?;
    let role = ops::workspace_role(conn, ws, user)?.unwrap_or_default();
    let admin = convs::is_admin(&role);
    Ok(match s["call_webinars"].as_str().unwrap_or("managers") {
        "off" => false,
        "admins" => admin,
        "members" => true,
        _ => convs::may_manage(conn, ws, conv, user, admin)?,
    })
}

/// Checks a `webinar` start body (P 9.5.5).
pub(crate) fn check_start(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    kind: &str,
    w: &StartWebinar,
) -> Result<WebinarStart> {
    if !matches!(kind, "channel" | "private") {
        return Err(field(
            "webinar",
            "a webinar is a call of a channel or a private channel",
        ));
    }
    if !may_start(conn, ws, user, conv)? {
        return Err(StoreError::PolicyForbidden {
            policy: "call_webinars",
            message: "This workspace does not let you start a webinar.".into(),
        });
    }
    let dedupe = |v: &[String], skip: &[String]| -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for x in v {
            if x != user && !out.contains(x) && !skip.contains(x) {
                out.push(x.clone());
            }
        }
        out
    };
    let hosts = dedupe(&w.hosts, &[]);
    let panelists = dedupe(&w.panelists, &hosts);
    if hosts.len() > MAX_HOSTS || panelists.len() > MAX_PANELISTS {
        return Err(field(
            "webinar",
            "a webinar names at most 9 hosts and 49 panelists",
        ));
    }
    for m in hosts.iter().chain(&panelists) {
        if !ops::is_conv_member(conn, conv, m)? {
            return Err(field(
                "webinar",
                "panelists and hosts must be members of the conversation",
            ));
        }
    }
    Ok(WebinarStart {
        hosts,
        panelists,
        qa: w.qa.unwrap_or(true),
    })
}

pub(crate) fn seed_roles(
    conn: &Connection,
    call: &str,
    starter: &str,
    w: &WebinarStart,
) -> Result<()> {
    let put = |who: &str, role: &str| {
        conn.execute(
            "INSERT INTO call_roles (call, user, role) VALUES (?1, ?2, ?3)
             ON CONFLICT(call, user) DO UPDATE SET role = excluded.role",
            params![call, who, role],
        )
    };
    put(starter, ROLE_HOST)?;
    for h in &w.hosts {
        put(h, ROLE_HOST)?;
    }
    for p in &w.panelists {
        put(p, ROLE_PANELIST)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- roles

/// A role change to announce: the person's sockets get `call_role`, a
/// guest's socket `role`, and their media sessions the new rights.
#[derive(Clone, Debug)]
pub struct RoleChange {
    pub workspace: String,
    pub conversation: String,
    pub call: String,
    pub user: String,
    pub role: String,
    pub by: String,
}

/// A live webinar the caller can see, or `NotFound`.
fn live_webinar(conn: &Connection, ws: &str, actor: &str, call: &str) -> Result<CallRow> {
    let not_found = || StoreError::NotFound("call".into());
    let row = find(conn, call)?.ok_or_else(not_found)?;
    if let Some(guest) = actor.strip_prefix("guest:") {
        if row.ended.is_some() || !super::call_guests::is_admitted(conn, guest, call)? {
            return Err(not_found());
        }
    } else {
        ops::require_ws_member(conn, ws, actor)?;
        if row.ended.is_some() || !ops::is_conv_member(conn, &row.conversation, actor)? {
            return Err(not_found());
        }
    }
    if !is_webinar(&row) {
        return Err(reason("not_webinar", "This call is not a webinar."));
    }
    Ok(row)
}

/// Whether `who` (a user id or `guest:<id>`) is in the call now.
fn in_call(conn: &Connection, call: &str, who: &str) -> Result<bool> {
    super::calls::is_participant(conn, who, call)
}

fn require_in_call(conn: &Connection, call: &str, who: &str) -> Result<()> {
    if in_call(conn, call, who)? {
        Ok(())
    } else {
        Err(StoreError::Forbidden("join the call first".into()))
    }
}

pub(crate) fn set_role(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    call: &str,
    target: &str,
    role: &str,
    limits: WebinarLimits,
) -> Result<Option<RoleChange>> {
    let row = live_webinar(tx.conn, ws, actor, call)?;
    require_in_call(tx.conn, call, actor)?;
    if !matches!(role, ROLE_HOST | ROLE_PANELIST | ROLE_ATTENDEE) {
        return Err(field("role", "role is host, panelist or attendee"));
    }
    if !in_call(tx.conn, call, target)? {
        return Err(StoreError::NotFound("participant".into()));
    }
    let mine = role_of(tx.conn, &row, actor)?;
    let theirs = role_of(tx.conn, &row, target)?;
    let manager = {
        let wrole = ops::workspace_role(tx.conn, ws, actor)?.unwrap_or_default();
        convs::may_manage(
            tx.conn,
            ws,
            &row.conversation,
            actor,
            convs::is_admin(&wrole),
        )?
    };
    let own = actor == target;
    let allowed = mine == ROLE_HOST
        || (own && mine == ROLE_PANELIST && role == ROLE_ATTENDEE)
        || (own && manager && role == ROLE_HOST);
    if !allowed {
        return Err(StoreError::Forbidden(
            "only a host may change someone's role".into(),
        ));
    }
    if target.starts_with("guest:") && role == ROLE_HOST {
        return Err(field("role", "a guest cannot be a host"));
    }
    if theirs == role {
        return Ok(None);
    }
    if theirs == ROLE_HOST {
        let hosts: i64 = tx.conn.query_row(
            "SELECT CAST(COUNT(*) AS BIGINT) FROM call_roles WHERE call = ?1 AND role = 'host'",
            [call],
            |r| r.get(0),
        )?;
        if hosts <= 1 {
            return Err(reason("last_host", "The last host cannot be demoted."));
        }
    }
    if theirs == ROLE_ATTENDEE && stage_count(tx.conn, &row)? >= limits.stage {
        return Err(StoreError::LimitReached {
            limit: "stage",
            message: "The stage is full.".into(),
        });
    }
    if role == ROLE_ATTENDEE {
        tx.conn.execute(
            "DELETE FROM call_roles WHERE call = ?1 AND user = ?2",
            params![call, target],
        )?;
    } else {
        tx.conn.execute(
            "INSERT INTO call_roles (call, user, role) VALUES (?1, ?2, ?3)
             ON CONFLICT(call, user) DO UPDATE SET role = excluded.role",
            params![call, target, role],
        )?;
    }
    // Any change lowers the hand and turns the microphone, camera and
    // screen off: the person starts muted wherever they land.
    if let Some(g) = target.strip_prefix("guest:") {
        tx.conn.execute(
            "UPDATE call_guests SET hand = 0, hand_ts = 0 WHERE id = ?1 AND call = ?2",
            params![g, call],
        )?;
    } else {
        tx.conn.execute(
            "UPDATE call_participants SET muted = 1, camera = 0, screen = 0, hand = 0, hand_ts = 0
             WHERE call = ?1 AND user = ?2 AND left IS NULL",
            params![call, target],
        )?;
    }
    tx.emit(
        &row.workspace,
        Some(&row.conversation),
        Audience::Conversation,
        "call_updated",
        json!({ "conversation": row.conversation, "call": row.id }),
    )?;
    tx.note_audience(call);
    Ok(Some(RoleChange {
        workspace: row.workspace,
        conversation: row.conversation,
        call: call.to_owned(),
        user: target.to_owned(),
        role: role.to_owned(),
        by: actor.to_owned(),
    }))
}

/// `GET /calls/{id}/attendees`: raised hands first by when they went up,
/// then by join time. The cursor is an offset.
pub(crate) fn attendees(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    call: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<Page<CallAttendee>> {
    let row = live_webinar(conn, ws, viewer, call)?;
    require_in_call(conn, call, viewer)?;
    if !on_stage(conn, &row, viewer)? {
        return Err(StoreError::Forbidden(
            "only hosts and panelists see the attendees".into(),
        ));
    }
    let mut items: Vec<CallAttendee> = vec![];
    {
        let mut st = conn.prepare_cached(
            "SELECT p.user, p.hand, p.hand_ts, p.joined FROM call_participants p
             WHERE p.call = ?1 AND p.left IS NULL
               AND NOT EXISTS (SELECT 1 FROM call_roles r WHERE r.call = p.call AND r.user = p.user)",
        )?;
        let rows = st.query_map([call], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for r in rows {
            let (user, hand, ts, joined) = r?;
            items.push(CallAttendee {
                display_name: notify::display(conn, &user),
                user,
                guest: false,
                hand,
                hand_ts: (hand && ts > 0).then(|| u(ts)),
                joined: u(joined),
            });
        }
    }
    {
        let mut st = conn.prepare_cached(
            "SELECT g.id, g.display_name, g.hand, g.hand_ts, g.created FROM call_guests g
             WHERE g.call = ?1 AND g.state = 'admitted'
               AND NOT EXISTS (SELECT 1 FROM call_roles r WHERE r.call = g.call AND r.user = 'guest:' || g.id)",
        )?;
        let rows = st.query_map([call], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        for r in rows {
            let (id, name, hand, ts, joined) = r?;
            items.push(CallAttendee {
                user: format!("guest:{id}"),
                display_name: name,
                guest: true,
                hand,
                hand_ts: (hand && ts > 0).then(|| u(ts)),
                joined: u(joined),
            });
        }
    }
    items.sort_by(|a, b| {
        (!a.hand, a.hand_ts.unwrap_or(0), a.joined, &a.user).cmp(&(
            !b.hand,
            b.hand_ts.unwrap_or(0),
            b.joined,
            &b.user,
        ))
    });
    let start: usize = match cursor {
        None | Some("") => 0,
        Some(c) => c
            .parse()
            .map_err(|_| field("cursor", "not a cursor of this list"))?,
    };
    let page: Vec<CallAttendee> = items.iter().skip(start).take(limit).cloned().collect();
    let next = start + page.len();
    Ok(Page {
        next_cursor: (next < items.len()).then(|| next.to_string()),
        items: page,
    })
}

/// A guest raises or lowers a hand. `None` inside the 500 ms window (as a
/// member's flags); otherwise whether the guest is an attendee.
pub(crate) fn guest_hand(
    tx: &mut Tx,
    guest: &str,
    call: &str,
    up: bool,
) -> Result<Option<GuestHand>> {
    let Some(row) = find(tx.conn, call)? else {
        return Err(StoreError::NotFound("call".into()));
    };
    let cur: Option<(bool, i64)> = tx
        .conn
        .query_row(
            "SELECT hand, flags_at FROM call_guests WHERE id = ?1 AND call = ?2 AND state = 'admitted'",
            params![guest, call],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((was, at)) = cur else {
        return Err(StoreError::NotFound("guest".into()));
    };
    if at > 0 && tx.now < u(at) + super::calls::FLAG_MIN_US {
        return Ok(None);
    }
    // A hand kept up keeps the time it went up. Chosen here rather than
    // with `CASE WHEN ?5 < 0` in SQL: PostgreSQL types that parameter from
    // the literal as a 32-bit integer, too small for a time in microseconds.
    let keep = up && was;
    let ts = if up { i(tx.now) } else { 0 };
    tx.conn.execute(
        "UPDATE call_guests SET hand = ?3, flags_at = ?4,
           hand_ts = CASE WHEN ?6 THEN hand_ts ELSE ?5 END
         WHERE id = ?1 AND call = ?2",
        params![guest, call, up, i(tx.now), ts, keep],
    )?;
    let who = format!("guest:{guest}");
    let attendee = !on_stage(tx.conn, &row, &who)?;
    if attendee && was != up {
        tx.note_audience(call);
    }
    Ok(Some(GuestHand {
        workspace: row.workspace,
        conversation: row.conversation,
        attendee,
        changed: was != up,
    }))
}

#[derive(Clone, Debug)]
pub struct GuestHand {
    pub workspace: String,
    pub conversation: String,
    pub attendee: bool,
    pub changed: bool,
}

// ---------------------------------------------------------------- Q&A

/// A question as stored, before it is shown to someone.
#[derive(Clone, Debug)]
pub struct StoredQuestion {
    pub id: String,
    pub author: String,
    pub anonymous: bool,
    pub text: String,
    pub ts: u64,
    pub state: String,
    pub votes: u32,
}

impl StoredQuestion {
    /// The question as `reader` sees it (`None`: as a frame shows it).
    pub fn shown(&self, reader: Option<&str>, voted: bool) -> CallQuestion {
        CallQuestion {
            id: self.id.clone(),
            text: self.text.clone(),
            author: (!self.anonymous).then(|| self.author.clone()),
            anonymous: self.anonymous,
            ts: self.ts,
            votes: self.votes,
            voted: reader.is_some() && voted,
            state: self.state.clone(),
            mine: reader.is_some_and(|r| r == self.author),
            deleted: false,
        }
    }
}

/// What a Q&A write asks the route to announce.
#[derive(Clone, Debug)]
pub struct QuestionNotice {
    pub workspace: String,
    pub question: StoredQuestion,
    pub people: CallPeople,
    pub deleted: bool,
}

fn qa_row(conn: &Connection, ws: &str, who: &str, call: &str) -> Result<CallRow> {
    let not_found = || StoreError::NotFound("call".into());
    let row = find(conn, call)?.ok_or_else(not_found)?;
    if !who.starts_with("guest:") {
        ops::require_ws_member(conn, ws, who)?;
        if !ops::is_conv_member(conn, &row.conversation, who)? {
            return Err(not_found());
        }
    }
    if row.ended.is_some() || (who.starts_with("guest:") && !in_call(conn, call, who)?) {
        return Err(not_found());
    }
    if !is_webinar(&row) || !row.qa {
        return Err(reason("qa_off", "Questions are off in this call."));
    }
    require_in_call(conn, call, who)?;
    Ok(row)
}

fn question(conn: &Connection, call: &str, id: &str) -> Result<StoredQuestion> {
    conn.query_row(
        "SELECT q.id, q.author, q.anonymous, q.text, q.ts, q.state,
           (SELECT CAST(COUNT(*) AS BIGINT) FROM call_question_votes v WHERE v.question = q.id)
         FROM call_questions q WHERE q.id = ?1 AND q.call = ?2",
        params![id, call],
        stored,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("question".into()))
}

fn stored(r: &super::db::Row) -> rusqlite::Result<StoredQuestion> {
    Ok(StoredQuestion {
        id: r.get(0)?,
        author: r.get(1)?,
        anonymous: r.get(2)?,
        text: r.get(3)?,
        ts: u(r.get(4)?),
        state: r.get(5)?,
        votes: r.get::<_, i64>(6)? as u32,
    })
}

/// A question's text: 1 to 500 characters after trimming, no control
/// characters but newlines.
pub fn question_text(text: &str) -> Result<String> {
    let t = text.trim();
    let n = t.chars().count();
    if n == 0 || n > MAX_QUESTION_CHARS || t.chars().any(|c| c.is_control() && c != '\n') {
        return Err(field(
            "text",
            "a question is 1 to 500 characters, without control characters",
        ));
    }
    Ok(t.to_owned())
}

pub(crate) fn ask(
    tx: &mut Tx,
    ws: &str,
    who: &str,
    call: &str,
    text: &str,
    anonymous: bool,
) -> Result<QuestionNotice> {
    let row = qa_row(tx.conn, ws, who, call)?;
    let text = question_text(text)?;
    let n: i64 = tx.conn.query_row(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM call_questions WHERE call = ?1",
        [call],
        |r| r.get(0),
    )?;
    if n >= MAX_QUESTIONS {
        return Err(StoreError::LimitReached {
            limit: "questions",
            message: format!("a webinar takes at most {MAX_QUESTIONS} questions"),
        });
    }
    let id = new_id("cq_");
    tx.conn.execute(
        "INSERT INTO call_questions (id, call, author, anonymous, text, ts, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open')",
        params![id, call, who, anonymous, text, i(tx.now)],
    )?;
    Ok(QuestionNotice {
        workspace: row.workspace.clone(),
        question: question(tx.conn, call, &id)?,
        people: people(tx.conn, &row)?,
        deleted: false,
    })
}

/// Every question `reader` may see: all of them for the stage; open and
/// answered ones, and their own dismissed ones, for attendees. Open by
/// votes then time, then answered, then dismissed.
pub(crate) fn questions(
    conn: &Connection,
    ws: &str,
    reader: &str,
    call: &str,
) -> Result<Vec<CallQuestion>> {
    let row = qa_row(conn, ws, reader, call)?;
    let stage = on_stage(conn, &row, reader)?;
    let mut st = conn.prepare_cached(
        "SELECT q.id, q.author, q.anonymous, q.text, q.ts, q.state,
           (SELECT CAST(COUNT(*) AS BIGINT) FROM call_question_votes v WHERE v.question = q.id),
           EXISTS (SELECT 1 FROM call_question_votes v WHERE v.question = q.id AND v.user = ?2)
         FROM call_questions q WHERE q.call = ?1",
    )?;
    let rows = st.query_map(params![call, reader], |r| {
        Ok((stored(r)?, r.get::<_, bool>(7)?))
    })?;
    let mut out = vec![];
    for r in rows {
        let (q, voted) = r?;
        if !stage && q.state == "dismissed" && q.author != reader {
            continue;
        }
        out.push(q.shown(Some(reader), voted));
    }
    let rank = |s: &str| match s {
        "open" => 0,
        "answered" => 1,
        _ => 2,
    };
    out.sort_by(|a, b| {
        rank(&a.state)
            .cmp(&rank(&b.state))
            .then_with(|| {
                if a.state == "open" {
                    b.votes.cmp(&a.votes)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then(a.ts.cmp(&b.ts))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

/// Votes or unvotes. `Some` with the workspace when the count changed.
pub(crate) fn vote(
    tx: &mut Tx,
    ws: &str,
    who: &str,
    call: &str,
    id: &str,
    on: bool,
) -> Result<Option<String>> {
    let row = qa_row(tx.conn, ws, who, call)?;
    let q = question(tx.conn, call, id)?;
    if q.author == who {
        return Err(reason("own", "Nobody votes for their own question."));
    }
    let n = if on {
        tx.conn.execute(
            "INSERT INTO call_question_votes (call, question, user) VALUES (?1, ?2, ?3)
             ON CONFLICT(question, user) DO NOTHING",
            params![call, id, who],
        )?
    } else {
        tx.conn.execute(
            "DELETE FROM call_question_votes WHERE question = ?1 AND user = ?2",
            params![id, who],
        )?
    };
    Ok((n > 0).then_some(row.workspace))
}

pub(crate) fn set_question_state(
    tx: &mut Tx,
    ws: &str,
    who: &str,
    call: &str,
    id: &str,
    state: &str,
) -> Result<Option<QuestionNotice>> {
    let row = qa_row(tx.conn, ws, who, call)?;
    if !on_stage(tx.conn, &row, who)? {
        return Err(StoreError::Forbidden(
            "only hosts and panelists answer or dismiss questions".into(),
        ));
    }
    if !matches!(state, "open" | "answered" | "dismissed") {
        return Err(field("state", "state is open, answered or dismissed"));
    }
    let q = question(tx.conn, call, id)?;
    if q.state == state {
        return Ok(None);
    }
    tx.conn.execute(
        "UPDATE call_questions SET state = ?3 WHERE id = ?1 AND call = ?2",
        params![id, call, state],
    )?;
    Ok(Some(QuestionNotice {
        workspace: row.workspace.clone(),
        question: question(tx.conn, call, id)?,
        people: people(tx.conn, &row)?,
        deleted: false,
    }))
}

pub(crate) fn delete_question(
    tx: &mut Tx,
    ws: &str,
    who: &str,
    call: &str,
    id: &str,
) -> Result<QuestionNotice> {
    let row = qa_row(tx.conn, ws, who, call)?;
    let q = question(tx.conn, call, id)?;
    let host = role_of(tx.conn, &row, who)? == ROLE_HOST;
    if !(host || (q.author == who && q.state == "open")) {
        return Err(StoreError::Forbidden(
            "only its author, while it is open, or a host deletes a question".into(),
        ));
    }
    tx.conn
        .execute("DELETE FROM call_question_votes WHERE question = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM call_questions WHERE id = ?1", [id])?;
    Ok(QuestionNotice {
        workspace: row.workspace.clone(),
        question: q,
        people: people(tx.conn, &row)?,
        deleted: true,
    })
}

/// The vote counts of some questions of a call (deleted ones are absent).
pub(crate) fn vote_counts(
    conn: &Connection,
    call: &str,
    ids: &[String],
) -> Result<BTreeMap<String, u32>> {
    let mut out = BTreeMap::new();
    for id in ids {
        if let Ok(q) = question(conn, call, id) {
            out.insert(q.id, q.votes);
        }
    }
    Ok(out)
}

/// What the audience frame of a call needs: the workspace, conversation,
/// counts and the conversation's members. `None` for a call that is not a
/// live webinar.
#[derive(Clone, Debug)]
pub struct AudienceNotice {
    pub workspace: String,
    pub conversation: String,
    pub attendees: u32,
    pub hands: u32,
    pub members: Vec<String>,
}

pub(crate) fn audience_notice(conn: &Connection, call: &str) -> Result<Option<AudienceNotice>> {
    let Some(row) = find(conn, call)? else {
        return Ok(None);
    };
    if row.ended.is_some() || !is_webinar(&row) {
        return Ok(None);
    }
    let (attendees, hands) = counts(conn, call)?;
    Ok(Some(AudienceNotice {
        members: ops::conversation_audience(conn, &row.conversation)?,
        workspace: row.workspace,
        conversation: row.conversation,
        attendees,
        hands,
    }))
}

/// A live call's workspace and people (for frames the route sends).
pub(crate) fn call_people(conn: &Connection, call: &str) -> Result<Option<(CallRow, CallPeople)>> {
    let Some(row) = find(conn, call)? else {
        return Ok(None);
    };
    if row.ended.is_some() {
        return Ok(None);
    }
    let p = people(conn, &row)?;
    Ok(Some((row, p)))
}

impl SqliteStorage {
    pub fn set_call_role(
        &self,
        ws: &str,
        actor: &str,
        call: &str,
        target: &str,
        role: &str,
        limits: WebinarLimits,
    ) -> Result<Committed<Option<RoleChange>>> {
        self.write(|t| set_role(t, ws, actor, call, target, role, limits))
    }

    pub fn call_attendees(
        &self,
        ws: &str,
        viewer: &str,
        call: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Page<CallAttendee>> {
        self.read(|c| attendees(c, ws, viewer, call, cursor, limit))
    }

    pub fn call_guest_hand(
        &self,
        guest: &str,
        call: &str,
        up: bool,
    ) -> Result<Committed<Option<GuestHand>>> {
        self.write(|t| guest_hand(t, guest, call, up))
    }

    pub fn ask_call_question(
        &self,
        ws: &str,
        who: &str,
        call: &str,
        text: &str,
        anonymous: bool,
    ) -> Result<Committed<QuestionNotice>> {
        self.write(|t| ask(t, ws, who, call, text, anonymous))
    }

    pub fn call_questions(&self, ws: &str, reader: &str, call: &str) -> Result<Vec<CallQuestion>> {
        self.read(|c| questions(c, ws, reader, call))
    }

    pub fn vote_call_question(
        &self,
        ws: &str,
        who: &str,
        call: &str,
        id: &str,
        on: bool,
    ) -> Result<Committed<Option<String>>> {
        self.write(|t| vote(t, ws, who, call, id, on))
    }

    pub fn set_call_question_state(
        &self,
        ws: &str,
        who: &str,
        call: &str,
        id: &str,
        state: &str,
    ) -> Result<Committed<Option<QuestionNotice>>> {
        self.write(|t| set_question_state(t, ws, who, call, id, state))
    }

    pub fn delete_call_question(
        &self,
        ws: &str,
        who: &str,
        call: &str,
        id: &str,
    ) -> Result<Committed<QuestionNotice>> {
        self.write(|t| delete_question(t, ws, who, call, id))
    }

    pub fn call_question_votes(&self, call: &str, ids: &[String]) -> Result<BTreeMap<String, u32>> {
        self.read(|c| vote_counts(c, call, ids))
    }

    pub fn call_audience_notice(&self, call: &str) -> Result<Option<AudienceNotice>> {
        self.read(|c| audience_notice(c, call))
    }

    /// The people of a live call, split into stage and audience.
    pub fn call_people(&self, call: &str) -> Result<Option<(String, String, CallPeople)>> {
        self.read(
            |c| Ok(call_people(c, call)?.map(|(row, p)| (row.workspace, row.conversation, p))),
        )
    }

    /// The stage of a live webinar (members and `guest:<id>`); `None` for a
    /// meeting or a call that is gone (E2EE rosters, P 9.5.5).
    pub fn call_stage(&self, call: &str) -> Result<Option<Vec<String>>> {
        self.read(|c| {
            let Some(row) = find(c, call)? else {
                return Ok(None);
            };
            if row.ended.is_some() || !is_webinar(&row) {
                return Ok(None);
            }
            Ok(Some(roles(c, call)?.into_keys().collect()))
        })
    }

    /// `Some(qa)` for a webinar, `None` for a meeting.
    pub fn call_webinar_qa(&self, call: &str) -> Result<Option<bool>> {
        self.read(|c| Ok(find(c, call)?.filter(is_webinar).map(|r| r.qa)))
    }

    /// The role of a person in a webinar and the webinar's workspace;
    /// `None` for a meeting or a call that is gone.
    pub fn call_webinar_role(&self, call: &str, who: &str) -> Result<Option<(String, String)>> {
        self.read(|c| match find(c, call)?.filter(is_webinar) {
            Some(row) => Ok(Some((role_of(c, &row, who)?, row.workspace))),
            None => Ok(None),
        })
    }

    /// The role of a person in a call (`panelist` in a meeting).
    pub fn call_role_of(&self, call: &str, who: &str) -> Result<String> {
        self.read(|c| match find(c, call)? {
            Some(row) => role_of(c, &row, who),
            None => Ok(ROLE_PANELIST.to_owned()),
        })
    }
}
