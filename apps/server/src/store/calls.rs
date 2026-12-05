//! Calls (P 9.5): signalling only. The lifecycle of one call per
//! conversation, ringing with a 30 second deadline, missed-call counts, the
//! call's message in the conversation, and relayed flags. Deadlines are
//! jobs of the scheduler (`call_ring`, `call_idle`); nothing ticks.
//! Events hold ids only; frames are built from the rows at delivery.

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Call, CallFlags, Event, PutCallState, StartCall};
use serde_json::{Value, json};

use super::clock::new_id;
use super::convs::{self, Part};
use super::error::{Result, StoreError};
use super::jobs;
use super::mentions;
use super::notify::display;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// How long a ring lasts before it is a missed call, microseconds.
pub const RING_US: u64 = 30_000_000;
/// How long a lone participant waits before the call is ended, microseconds.
pub const IDLE_US: u64 = 300_000_000;
/// Smallest gap between two flag changes of one participant, microseconds.
pub const FLAG_MIN_US: u64 = 500_000;
/// Job kinds.
pub const KIND_RING: &str = "call_ring";
pub const KIND_IDLE: &str = "call_idle";
/// People one invitation names, and invitations one call takes.
pub const MAX_INVITE_BATCH: usize = 8;
pub const MAX_INVITES: i64 = 50;
/// The most times one person is rung into one call.
pub const MAX_RINGS_PER_PERSON: i64 = 3;
/// Longest call name, characters.
pub const MAX_NAME_CHARS: usize = 80;
/// Longest emoji of a call reaction, characters.
pub const MAX_REACTION_CHARS: usize = 64;

/// A relayed flag change: workspace, conversation, the flags, and whether
/// the person is a webinar attendee (whose hand goes to the stage only).
pub type StateChange = (String, String, CallFlags, bool);

/// The result of starting or joining a call. `room` stays on the server and
/// goes only into the join token.
#[derive(Clone, Debug)]
pub struct CallJoin {
    pub call: Call,
    pub room: String,
    pub started: bool,
    /// The joiner's role: `host`, `panelist` or `attendee` (`panelist` in a
    /// meeting, P 9.5.5).
    pub role: String,
    /// Whether the joiner is in the call now (an attendee is, though not in
    /// `call.participants`).
    pub in_call: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct CallRow {
    pub(crate) id: String,
    pub(crate) workspace: String,
    pub(crate) conversation: String,
    pub(crate) created_by: String,
    pub(crate) name: Option<String>,
    pub(crate) room: String,
    pub(crate) is_direct: bool,
    pub(crate) started: u64,
    pub(crate) ended: Option<u64>,
    pub(crate) message_ts: Option<u64>,
    /// `meeting` or `webinar`.
    pub(crate) kind: String,
    /// Questions are on (webinars).
    pub(crate) qa: bool,
}

const COLS: &str = "id, workspace, conversation, created_by, name, room, is_direct, started, ended, message_ts, kind, qa";

fn call_row(r: &crate::store::db::Row) -> rusqlite::Result<CallRow> {
    Ok(CallRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        conversation: r.get(2)?,
        created_by: r.get(3)?,
        name: r.get(4)?,
        room: r.get(5)?,
        is_direct: r.get(6)?,
        started: u(r.get(7)?),
        ended: r.get::<_, Option<i64>>(8)?.map(u),
        message_ts: r.get::<_, Option<i64>>(9)?.map(u),
        kind: r.get(10)?,
        qa: r.get(11)?,
    })
}

pub(crate) fn find(conn: &Connection, id: &str) -> Result<Option<CallRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM calls WHERE id = ?1"),
            [id],
            call_row,
        )
        .optional()?)
}

fn strings(conn: &Connection, sql: &str, call: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(sql)?;
    Ok(st
        .query_map([call], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn active_users(conn: &Connection, call: &str) -> Result<Vec<String>> {
    strings(
        conn,
        "SELECT user FROM call_participants WHERE call = ?1 AND left IS NULL ORDER BY joined, user",
        call,
    )
}

fn ringing_users(conn: &Connection, call: &str) -> Result<Vec<String>> {
    strings(
        conn,
        "SELECT user FROM call_rings WHERE call = ?1 AND state = 'ringing' ORDER BY user",
        call,
    )
}

pub(crate) fn view(conn: &Connection, row: &CallRow) -> Result<Call> {
    let webinar = super::webinars::is_webinar(row);
    let participants = if webinar {
        super::webinars::stage_members(conn, row)?
    } else {
        active_users(conn, &row.id)?
    };
    let mut states = std::collections::BTreeMap::new();
    let mut st = conn.prepare_cached(
        "SELECT user, muted, camera, screen, hand FROM call_participants
         WHERE call = ?1 AND left IS NULL",
    )?;
    for r in st.query_map([&row.id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            CallFlags {
                muted: r.get(1)?,
                camera: r.get(2)?,
                screen: r.get(3)?,
                hand: r.get(4)?,
            },
        ))
    })? {
        let (user, flags) = r?;
        // A webinar's states cover the stage only.
        if !webinar || participants.contains(&user) {
            states.insert(user, flags);
        }
    }
    Ok(Call {
        id: row.id.clone(),
        conversation: row.conversation.clone(),
        started: row.started,
        created_by: row.created_by.clone(),
        participants,
        is_direct: row.is_direct,
        name: row.name.clone(),
        ended: row.ended,
        ringing: ringing_users(conn, &row.id)?,
        states,
        message: row.message_ts,
        roster: Vec::new(),
        kind: row.kind.clone(),
        webinar: if webinar {
            Some(super::webinars::summary(conn, row)?)
        } else {
            None
        },
    })
}

/// `member_updated` for a person whose `in_call` just changed.
fn emit_in_call(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "member_updated",
        json!({ "user": user }),
    )
}

fn emit_call(tx: &mut Tx, row: &CallRow, kind: &str) -> Result<()> {
    tx.emit(
        &row.workspace,
        Some(&row.conversation),
        Audience::Conversation,
        kind,
        json!({ "conversation": row.conversation, "call": row.id }),
    )
}

fn emit_to(tx: &mut Tx, row: &CallRow, user: &str, kind: &str) -> Result<()> {
    tx.emit(
        &row.workspace,
        Some(&row.conversation),
        Audience::User(user.to_owned()),
        kind,
        json!({ "conversation": row.conversation, "call": row.id, "from": row.created_by }),
    )?;
    // A phone is rung too, and the push goes with the ring.
    match kind {
        "call_ring" => super::push::on_ring(
            tx,
            &row.workspace,
            &row.conversation,
            &row.id,
            user,
            &row.created_by,
        ),
        "call_ring_cancelled" => super::push::cancel_ring(tx.conn, &row.id, user),
        _ => Ok(()),
    }
}

fn room_name() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("system randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn ring_key(id: &str) -> String {
    format!("{KIND_RING}:{id}")
}

fn idle_key(id: &str) -> String {
    format!("{KIND_IDLE}:{id}")
}

fn arm_idle(tx: &Tx, id: &str) -> Result<()> {
    jobs::arm(
        tx.conn,
        KIND_IDLE,
        tx.now + IDLE_US,
        &json!({ "call": id }),
        &idle_key(id),
    )?;
    tx.arm_job();
    Ok(())
}

// ---------------------------------------------------------------- the message

fn duration_text(us: u64) -> String {
    let mins = us / 60_000_000;
    match mins {
        0 => "under a minute".into(),
        1..=59 => format!("{mins} min"),
        _ => format!("{} h {} min", mins / 60, mins % 60),
    }
}

fn set_message(tx: &mut Tx, row: &CallRow, parts: &[Part]) -> Result<()> {
    let Some(ts) = row.message_ts else {
        return Ok(());
    };
    let (mut inlines, mut text) = (vec![], String::new());
    for p in parts {
        match p {
            Part::User(id) => {
                inlines.push(json!({ "type": "user", "id": id }));
                text.push_str(&display(tx.conn, id));
            }
            Part::Text(t) => {
                inlines.push(json!({ "type": "text", "text": t }));
                text.push_str(t);
            }
        }
    }
    let mut blocks = vec![json!({ "type": "paragraph", "inlines": inlines })];
    if parts
        .iter()
        .any(|p| matches!(p, Part::Text(t) if t.starts_with("Call ended")))
        && let Some(b) = super::call_notes::link_block(tx.conn, &row.id)?
    {
        blocks.push(b);
    }
    let content = json!({ "blocks": blocks });
    tx.conn.execute(
        "UPDATE messages SET content_json = ?3, text = ?4 WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
        params![row.conversation, i(ts), content.to_string(), text],
    )?;
    tx.emit(
        &row.workspace,
        Some(&row.conversation),
        Audience::Conversation,
        "message_updated",
        json!({ "conversation": row.conversation, "ts": ts }),
    )
}

fn finish_message(tx: &mut Tx, row: &CallRow, outcome: &str) -> Result<()> {
    let who = strings(
        tx.conn,
        "SELECT user FROM call_participants WHERE call = ?1 ORDER BY joined, user",
        &row.id,
    )?;
    match outcome {
        "declined" => set_message(tx, row, &[Part::Text("Call declined")]),
        "missed" => set_message(
            tx,
            row,
            &[Part::Text("Missed call from "), Part::User(&row.created_by)],
        ),
        _ => {
            let dur = duration_text(tx.now.saturating_sub(row.started));
            let head = format!("Call ended, {dur}");
            let mut parts: Vec<Part> = vec![Part::Text(&head)];
            if who.len() > 1 {
                parts.push(Part::Text(", with "));
                for (n, w) in who.iter().enumerate() {
                    if n > 0 {
                        parts.push(Part::Text(if n + 1 == who.len() { " and " } else { ", " }));
                    }
                    parts.push(Part::User(w));
                }
            }
            set_message(tx, row, &parts)
        }
    }
}

// ---------------------------------------------------------------- misses

/// `users` did not answer: each gets `call_ring_cancelled` and the call's
/// message counts as a mention of them until they read it.
fn miss(tx: &mut Tx, row: &CallRow, users: &[String]) -> Result<()> {
    for user in users {
        tx.conn.execute(
            "UPDATE call_rings SET state = 'missed' WHERE call = ?1 AND user = ?2 AND state = 'ringing'",
            params![row.id, user],
        )?;
        emit_to(tx, row, user, "call_ring_cancelled")?;
        super::activity::add(
            tx,
            &row.workspace,
            user,
            "missed_call",
            &row.conversation,
            row.message_ts.unwrap_or(0),
            None,
            Some(&row.created_by),
            Some(&row.id),
        )?;
    }
    if let Some(ts) = row.message_ts
        && !users.is_empty()
    {
        let existing = mentions::stored(tx.conn, &row.conversation, ts)?;
        let mut now: std::collections::BTreeSet<String> = existing.iter().cloned().collect();
        now.extend(users.iter().cloned());
        mentions::record(tx, &row.workspace, &row.conversation, ts, &now, &existing)?;
    }
    Ok(())
}

fn end(tx: &mut Tx, row: &CallRow, outcome: &str) -> Result<()> {
    let leftover = ringing_users(tx.conn, &row.id)?;
    miss(tx, row, &leftover)?;
    let ever: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM call_participants WHERE call = ?1",
        [&row.id],
        |r| r.get(0),
    )?;
    let outcome = if outcome == "ended" && !leftover.is_empty() && ever <= 1 {
        "missed"
    } else {
        outcome
    };
    for u in active_users(tx.conn, &row.id)? {
        emit_in_call(tx, &row.workspace, &u)?;
    }
    tx.conn.execute(
        "UPDATE call_participants SET left = ?2 WHERE call = ?1 AND left IS NULL",
        params![row.id, i(tx.now)],
    )?;
    tx.conn.execute(
        "UPDATE calls SET ended = ?2, outcome = ?3 WHERE id = ?1",
        params![row.id, i(tx.now), outcome],
    )?;
    jobs::disarm(tx.conn, &ring_key(&row.id))?;
    jobs::disarm(tx.conn, &idle_key(&row.id))?;
    let mut done = row.clone();
    done.ended = Some(tx.now);
    // Guests are not participants: the call ending ends their admission and
    // their socket, and no waiting guest keeps a deadline alive.
    super::call_guests::on_call_ending(tx, &row.id)?;
    emit_call(tx, &done, "call_ended")?;
    finish_message(tx, &done, outcome)
}

// ---------------------------------------------------------------- lifecycle

fn is_dnd(conn: &Connection, user: &str, now: u64) -> bool {
    super::people::dnd_of(conn, user, now, false)
        .ok()
        .and_then(|d| d.enabled)
        .unwrap_or(false)
}

/// Calls are allowed in the workspace and in the conversation, else `403` naming
/// the policy (`calls_enabled` or `calls_allowed`).
fn require_calls(conn: &Connection, ws: &str, conv: &str) -> Result<()> {
    if !super::admin::settings_flag(conn, ws, "calls_enabled", true)? {
        return Err(StoreError::PolicyForbidden {
            policy: "calls_enabled",
            message: "Calls are turned off in this workspace.".into(),
        });
    }
    let allowed: bool = conn.query_row(
        "SELECT calls_allowed FROM conversations WHERE id = ?1",
        [conv],
        |r| r.get(0),
    )?;
    if !allowed {
        return Err(StoreError::PolicyForbidden {
            policy: "calls_allowed",
            message: "Calls are turned off in this channel.".into(),
        });
    }
    Ok(())
}

/// Ends the running calls of the workspace (those of `conv` when given): the
/// switch that allowed them was turned off.
pub(crate) fn end_active(tx: &mut Tx, ws: &str, conv: Option<&str>) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT id FROM calls WHERE workspace = ?1 AND ended IS NULL
             AND (?2 IS NULL OR conversation = ?2) ORDER BY id",
        )?;
        st.query_map(params![ws, conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        if let Some(row) = find(tx.conn, &id)? {
            end(tx, &row, "ended")?;
        }
    }
    Ok(())
}

pub(crate) fn start(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    req: StartCall,
    limits: super::webinars::WebinarLimits,
) -> Result<CallJoin> {
    let crow = ops::require_member(tx.conn, ws, user, conv)?;
    if crow.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    require_calls(tx.conn, ws, conv)?;
    let webinar = match &req.webinar {
        Some(w) => Some(super::webinars::check_start(
            tx.conn, ws, user, conv, &crow.kind, w,
        )?),
        None => None,
    };
    let active: Option<String> = tx
        .conn
        .query_row(
            "SELECT id FROM calls WHERE conversation = ?1 AND ended IS NULL",
            [conv],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = active {
        if webinar.is_some() {
            return Err(StoreError::Conflict(
                "a call is already active in this conversation".into(),
            ));
        }
        let row = find(tx.conn, &id)?.expect("active call row");
        return join(tx, &row, user, limits);
    }
    let name = match req.name.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(n) if n.chars().count() > MAX_NAME_CHARS || n.chars().any(char::is_control) => {
            return Err(StoreError::InvalidRequest(
                "a call name has at most 80 characters".into(),
            ));
        }
        Some(n) => Some(n.to_owned()),
    };
    let rings = webinar.is_none()
        && req.ring.unwrap_or(true)
        && matches!(crow.kind.as_str(), "direct" | "group");
    let id = new_id("ca_");
    let (kind, qa) = match &webinar {
        Some(w) => ("webinar", w.qa),
        None => ("meeting", false),
    };
    tx.conn.execute(
        "INSERT INTO calls (id, workspace, conversation, created_by, name, room, is_direct, started, kind, qa)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, ws, conv, user, name, room_name(), crow.kind == "direct", i(tx.now), kind, qa],
    )?;
    tx.conn.execute(
        "INSERT INTO call_participants (call, user, joined) VALUES (?1, ?2, ?3)",
        params![id, user, i(tx.now)],
    )?;
    emit_in_call(tx, ws, user)?;
    let started_text = if webinar.is_some() {
        " started a webinar"
    } else {
        " started a call"
    };
    let ts = convs::system_message(
        tx,
        ws,
        conv,
        user,
        &[Part::User(user), Part::Text(started_text)],
    )?;
    tx.conn.execute(
        "UPDATE calls SET message_ts = ?2 WHERE id = ?1",
        params![id, i(ts)],
    )?;
    let row = find(tx.conn, &id)?.expect("just inserted");
    if rings {
        for m in ops::conversation_audience(tx.conn, conv)? {
            if m == user {
                continue;
            }
            tx.conn.execute(
                "INSERT INTO call_rings (call, user, state) VALUES (?1, ?2, 'ringing')",
                params![id, m],
            )?;
            // Do-not-disturb: no ring, but the miss is still counted later.
            if !is_dnd(tx.conn, &m, tx.now) {
                emit_to(tx, &row, &m, "call_ring")?;
            }
        }
        jobs::arm(
            tx.conn,
            KIND_RING,
            tx.now + RING_US,
            &json!({ "call": id }),
            &ring_key(&id),
        )?;
    }
    if let Some(w) = &webinar {
        // The starter hosts; the people named are rung onto the stage. A
        // webinar never rings the channel.
        super::webinars::seed_roles(tx.conn, &id, user, w)?;
        let named: Vec<String> = w.named().filter(|m| *m != user).cloned().collect();
        for m in &named {
            tx.conn.execute(
                "INSERT INTO call_rings (call, user, state) VALUES (?1, ?2, 'ringing')",
                params![id, m],
            )?;
            if !is_dnd(tx.conn, m, tx.now) {
                emit_to(tx, &row, m, "call_ring")?;
            }
        }
        if !named.is_empty() {
            jobs::arm(
                tx.conn,
                KIND_RING,
                tx.now + RING_US,
                &json!({ "call": id }),
                &ring_key(&id),
            )?;
        }
    }
    arm_idle(tx, &id)?;
    emit_call(tx, &row, "call_started")?;
    Ok(CallJoin {
        call: view(tx.conn, &row)?,
        room: row.room,
        started: true,
        role: if webinar.is_some() {
            "host"
        } else {
            "panelist"
        }
        .to_owned(),
        in_call: true,
    })
}

fn join(
    tx: &mut Tx,
    row: &CallRow,
    user: &str,
    limits: super::webinars::WebinarLimits,
) -> Result<CallJoin> {
    if row.ended.is_some() {
        return Err(StoreError::Gone("call".into()));
    }
    let was_in: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_participants WHERE call = ?1 AND user = ?2 AND left IS NULL)",
        params![row.id, user],
        |r| r.get(0),
    )?;
    let role = super::webinars::role_of(tx.conn, row, user)?;
    let attendee = role == parla_protocol::ROLE_ATTENDEE;
    if !was_in && attendee {
        super::webinars::require_audience_room(tx.conn, &row.id, limits)?;
    }
    let mut changed = false;
    if !was_in {
        tx.conn.execute(
            "INSERT INTO call_participants (call, user, joined) VALUES (?1, ?2, ?3)
             ON CONFLICT(call, user) DO UPDATE SET joined = excluded.joined, left = NULL,
               muted = 0, camera = 0, screen = 0, hand = 0, flags_at = 0",
            params![row.id, user, i(tx.now)],
        )?;
        changed = true;
        emit_in_call(tx, &row.workspace, user)?;
        if active_users(tx.conn, &row.id)?.len() >= 2 {
            jobs::disarm(tx.conn, &idle_key(&row.id))?;
        }
    }
    let accepted = tx.conn.execute(
        "UPDATE call_rings SET state = 'accepted' WHERE call = ?1 AND user = ?2 AND state = 'ringing'",
        params![row.id, user],
    )?;
    if accepted > 0 {
        emit_to(tx, row, user, "call_ring_cancelled")?;
        changed = true;
        if ringing_users(tx.conn, &row.id)?.is_empty() {
            jobs::disarm(tx.conn, &ring_key(&row.id))?;
        }
    }
    // An attendee changes the audience numbers, not the call (P 9.5.5).
    if changed && attendee && accepted == 0 {
        tx.note_audience(&row.id);
    } else if changed {
        emit_call(tx, row, "call_updated")?;
    }
    Ok(CallJoin {
        call: view(tx.conn, row)?,
        room: row.room.clone(),
        started: false,
        role,
        in_call: true,
    })
}

/// A call a member may see: `NotFound` for anyone else.
fn visible(conn: &Connection, user: &str, id: &str) -> Result<CallRow> {
    let row = find(conn, id)?.ok_or_else(|| StoreError::NotFound("call".into()))?;
    if !ops::is_conv_member(conn, &row.conversation, user)? {
        return Err(StoreError::NotFound("call".into()));
    }
    Ok(row)
}

pub(crate) fn join_by_id(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    limits: super::webinars::WebinarLimits,
) -> Result<CallJoin> {
    let row = visible(tx.conn, user, id)?;
    ops::require_member(tx.conn, ws, user, &row.conversation)?;
    require_calls(tx.conn, ws, &row.conversation)?;
    join(tx, &row, user, limits)
}

fn leave_row(tx: &mut Tx, row: &CallRow, user: &str) -> Result<()> {
    if row.ended.is_some() {
        return Ok(());
    }
    let stage = super::webinars::on_stage(tx.conn, row, user)?;
    let n = tx.conn.execute(
        "UPDATE call_participants SET left = ?3, hand = 0, hand_ts = 0
         WHERE call = ?1 AND user = ?2 AND left IS NULL",
        params![row.id, user, i(tx.now)],
    )?;
    if n == 0 {
        return Ok(());
    }
    emit_in_call(tx, &row.workspace, user)?;
    let left = active_users(tx.conn, &row.id)?.len();
    if left == 0 {
        end(tx, row, "ended")
    } else {
        if stage {
            emit_call(tx, row, "call_updated")?;
        } else {
            tx.note_audience(&row.id);
        }
        if left == 1 {
            arm_idle(tx, &row.id)?;
        }
        Ok(())
    }
}

pub(crate) fn leave(tx: &mut Tx, user: &str, id: &str) -> Result<()> {
    let row = visible(tx.conn, user, id)?;
    leave_row(tx, &row, user)
}

/// The media server reports that `user` has been out of the call's media for
/// too long: the effects of leaving, whoever they are. A call that is gone or
/// a person who already left is not an error.
pub(crate) fn leave_of(tx: &mut Tx, user: &str, id: &str) -> Result<()> {
    match find(tx.conn, id)? {
        Some(row) => leave_row(tx, &row, user),
        None => Ok(()),
    }
}

/// The media server reports that nobody is left: the call ends.
pub(crate) fn end_of(tx: &mut Tx, id: &str) -> Result<()> {
    match find(tx.conn, id)? {
        Some(row) if row.ended.is_none() => end(tx, &row, "ended"),
        _ => Ok(()),
    }
}

/// Whether the call exists and has not ended.
pub(crate) fn is_live(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM calls WHERE id = ?1 AND ended IS NULL)",
        [id],
        |r| r.get(0),
    )?)
}

/// Whether `user` is in the call now and the call has not ended.
pub(crate) fn is_participant(conn: &Connection, user: &str, id: &str) -> Result<bool> {
    if let Some(guest) = user.strip_prefix("guest:") {
        return super::call_guests::is_admitted(conn, guest, id);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_participants p JOIN calls c ON c.id = p.call
         WHERE p.call = ?1 AND p.user = ?2 AND p.left IS NULL AND c.ended IS NULL)",
        params![id, user],
        |r| r.get(0),
    )?)
}

/// The people in a call now (empty when it ended).
pub(crate) fn active_of(conn: &Connection, id: &str) -> Result<Vec<String>> {
    match find(conn, id)? {
        Some(row) if row.ended.is_none() => active_users(conn, id),
        _ => Ok(vec![]),
    }
}

/// Who a reaction of `user` in the call goes to: the people in it now, the
/// sender included (the route drops their own sockets). `NotFound` for an
/// unknown or ended call and for a call the caller cannot see, `Forbidden`
/// for someone in the conversation who is not in the call.
pub(crate) fn reaction_audience(
    conn: &Connection,
    ws: &str,
    user: &str,
    id: &str,
) -> Result<Vec<String>> {
    ops::require_ws_member(conn, ws, user)?;
    let row = find(conn, id)?.ok_or_else(|| StoreError::NotFound("call".into()))?;
    if row.ended.is_some() || !ops::is_conv_member(conn, &row.conversation, user)? {
        return Err(StoreError::NotFound("call".into()));
    }
    let who = active_users(conn, id)?;
    if !who.iter().any(|u| u == user) {
        return Err(StoreError::Forbidden("join the call first".into()));
    }
    Ok(who)
}

/// Removes `target` from the call with the effects of a leave, plus
/// `call_participant_removed` naming who removed them. Only the person who
/// started the call or a conversation manager may; `NotFound` for an unknown
/// or ended call or a person not in it.
pub(crate) fn remove_participant(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    target: &str,
) -> Result<()> {
    ops::require_ws_member(tx.conn, ws, actor)?;
    let row = find(tx.conn, id)?.ok_or_else(|| StoreError::NotFound("call".into()))?;
    if row.ended.is_some() || !ops::is_conv_member(tx.conn, &row.conversation, actor)? {
        return Err(StoreError::NotFound("call".into()));
    }
    let role = ops::workspace_role(tx.conn, ws, actor)?.unwrap_or_default();
    let manager = convs::may_manage(
        tx.conn,
        ws,
        &row.conversation,
        actor,
        convs::is_admin(&role),
    )?;
    // In a webinar, hosts remove people too (P 9.5.5).
    let host = super::webinars::is_webinar(&row)
        && active_users(tx.conn, id)?.iter().any(|u| u == actor)
        && super::webinars::stage_role(tx.conn, id, actor)?.as_deref()
            == Some(parla_protocol::ROLE_HOST);
    if actor != row.created_by && !manager && !host {
        return Err(StoreError::Forbidden(
            "only the person who started the call or a manager may remove someone".into(),
        ));
    }
    if !active_users(tx.conn, id)?.iter().any(|u| u == target) {
        return Err(StoreError::NotFound("participant".into()));
    }
    let stage = super::webinars::on_stage(tx.conn, &row, target)?;
    leave_row(tx, &row, target)?;
    let payload = json!({
        "conversation": row.conversation,
        "call": row.id,
        "user": target,
        "by": actor,
    });
    if stage {
        tx.emit(
            &row.workspace,
            Some(&row.conversation),
            Audience::Conversation,
            "call_participant_removed",
            payload,
        )?;
    } else {
        // Nobody learns who is in the audience: the removed attendee and
        // the stage are told.
        let mut to = super::webinars::stage_members(tx.conn, &row)?;
        if !to.iter().any(|u| u == target) {
            to.push(target.to_owned());
        }
        for u in to {
            tx.emit(
                &row.workspace,
                Some(&row.conversation),
                Audience::User(u),
                "call_participant_removed",
                payload.clone(),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn decline(tx: &mut Tx, user: &str, id: &str) -> Result<()> {
    let row = visible(tx.conn, user, id)?;
    if row.ended.is_some() {
        return Err(StoreError::Conflict("this call has ended".into()));
    }
    let n = tx.conn.execute(
        "UPDATE call_rings SET state = 'declined' WHERE call = ?1 AND user = ?2 AND state = 'ringing'",
        params![row.id, user],
    )?;
    if n == 0 {
        return Err(StoreError::Conflict("you are not being called".into()));
    }
    emit_to(tx, &row, user, "call_ring_cancelled")?;
    if row.is_direct {
        return end(tx, &row, "declined");
    }
    if ringing_users(tx.conn, &row.id)?.is_empty() {
        jobs::disarm(tx.conn, &ring_key(&row.id))?;
    }
    emit_call(tx, &row, "call_updated")
}

/// A participant rings people into a call that already started. Each must
/// be in the conversation; for a channel a person outside it is added first
/// (which the invite policy governs), a direct or group conversation never
/// gains people. Do-not-disturb keeps the ring signal back, as for a call
/// that rings at its start; the ring job times the rest out.
pub(crate) fn invite(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    targets: &[String],
) -> Result<Call> {
    let row = visible(tx.conn, user, id)?;
    let crow = ops::require_member(tx.conn, ws, user, &row.conversation)?;
    if row.ended.is_some() {
        return Err(StoreError::Gone("call".into()));
    }
    if !active_users(tx.conn, id)?.iter().any(|u| u == user) {
        return Err(StoreError::Forbidden("join the call first".into()));
    }
    if !super::webinars::on_stage(tx.conn, &row, user)? {
        return Err(StoreError::Forbidden(
            "attendees of a webinar do not ring people".into(),
        ));
    }
    let mut want: Vec<String> = vec![];
    for t in targets {
        if t != user && !want.contains(t) {
            want.push(t.clone());
        }
    }
    if want.is_empty() || want.len() > MAX_INVITE_BATCH {
        return Err(StoreError::InvalidRequest(
            "user_ids names 1 to 8 other people".into(),
        ));
    }
    let used: i64 = tx.conn.query_row(
        "SELECT CAST(COALESCE(SUM(rings), 0) AS BIGINT) FROM call_rings WHERE call = ?1 AND invited_by IS NOT NULL",
        [id],
        |r| r.get(0),
    )?;
    if used + want.len() as i64 > MAX_INVITES {
        return Err(StoreError::TooLarge(format!(
            "a call takes at most {MAX_INVITES} invitations"
        )));
    }
    let active = active_users(tx.conn, id)?;
    let ringing = ringing_users(tx.conn, id)?;
    for t in &want {
        if ops::workspace_role(tx.conn, ws, t)?.is_none() {
            return Err(StoreError::InvalidRequest(
                "user_ids must be workspace members".into(),
            ));
        }
        if !ops::is_conv_member(tx.conn, &row.conversation, t)? {
            if matches!(crow.kind.as_str(), "direct" | "group") {
                return Err(StoreError::Forbidden(
                    "cannot add people to a direct conversation".into(),
                ));
            }
            ops::add_members(tx, ws, user, &row.conversation, std::slice::from_ref(t))?;
        }
    }
    let mut rang = false;
    for t in &want {
        if active.contains(t) || ringing.contains(t) {
            continue;
        }
        let before: Option<(String, i64)> = tx
            .conn
            .query_row(
                "SELECT state, rings FROM call_rings WHERE call = ?1 AND user = ?2",
                params![id, t],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((state, rings)) = &before {
            if state == "declined" {
                return Err(StoreError::Conflict("this person declined the call".into()));
            }
            if *rings >= MAX_RINGS_PER_PERSON {
                return Err(StoreError::Conflict(format!(
                    "a person is rung at most {MAX_RINGS_PER_PERSON} times into one call"
                )));
            }
        }
        let n = tx.conn.execute(
            "UPDATE call_rings SET state = 'ringing', invited_by = ?3, rings = rings + 1
             WHERE call = ?1 AND user = ?2",
            params![id, t, user],
        )?;
        if n == 0 {
            tx.conn.execute(
                "INSERT INTO call_rings (call, user, state, invited_by) VALUES (?1, ?2, 'ringing', ?3)",
                params![id, t, user],
            )?;
        }
        rang = true;
        if !is_dnd(tx.conn, t, tx.now) {
            tx.emit(
                &row.workspace,
                Some(&row.conversation),
                Audience::User(t.clone()),
                "call_ring",
                json!({ "conversation": row.conversation, "call": row.id, "from": user }),
            )?;
            super::push::on_ring(tx, &row.workspace, &row.conversation, &row.id, t, user)?;
        }
    }
    if rang {
        jobs::arm(
            tx.conn,
            KIND_RING,
            tx.now + RING_US,
            &json!({ "call": id }),
            &ring_key(id),
        )?;
        tx.arm_job();
        emit_call(tx, &row, "call_updated")?;
    }
    view(tx.conn, &row)
}

/// The ring deadline: everyone still ringing missed the call.
pub(crate) fn expire_ring(tx: &mut Tx, id: &str) -> Result<()> {
    let Some(row) = find(tx.conn, id)? else {
        return Ok(());
    };
    if row.ended.is_some() {
        return Ok(());
    }
    let late = ringing_users(tx.conn, id)?;
    if late.is_empty() {
        return Ok(());
    }
    miss(tx, &row, &late)?;
    if row.is_direct {
        end(tx, &row, "missed")
    } else {
        emit_call(tx, &row, "call_updated")
    }
}

/// The idle deadline: a call left with at most one person ends.
pub(crate) fn idle_end(tx: &mut Tx, id: &str) -> Result<()> {
    let Some(row) = find(tx.conn, id)? else {
        return Ok(());
    };
    if row.ended.is_some() || active_users(tx.conn, id)?.len() >= 2 {
        return Ok(());
    }
    end(tx, &row, "ended")
}

/// Announces the call again: a device joined its group without changing who
/// is in the call, and the call's `roster` rides on `call_updated` (D 6.2).
pub(crate) fn touch(tx: &mut Tx, id: &str) -> Result<()> {
    if let Some(row) = find(tx.conn, id)?
        && row.ended.is_none()
    {
        emit_call(tx, &row, "call_updated")?;
    }
    Ok(())
}

/// Applies a flag change. `None` when it was dropped by the rate limit; the
/// flags are then what the relay should send.
pub(crate) fn set_state(
    tx: &mut Tx,
    user: &str,
    id: &str,
    p: &PutCallState,
) -> Result<Option<(CallRow, CallFlags, bool)>> {
    let row = visible(tx.conn, user, id)?;
    if row.ended.is_some() {
        return Err(StoreError::Conflict("this call has ended".into()));
    }
    let cur: Option<(CallFlags, i64)> = tx
        .conn
        .query_row(
            "SELECT muted, camera, screen, hand, flags_at FROM call_participants
             WHERE call = ?1 AND user = ?2 AND left IS NULL",
            params![id, user],
            |r| {
                Ok((
                    CallFlags {
                        muted: r.get(0)?,
                        camera: r.get(1)?,
                        screen: r.get(2)?,
                        hand: r.get(3)?,
                    },
                    r.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((mut f, at)) = cur else {
        return Err(StoreError::Forbidden("join the call first".into()));
    };
    let attendee = !super::webinars::on_stage(tx.conn, &row, user)?;
    if attendee && (p.muted.is_some() || p.camera.is_some() || p.screen.is_some()) {
        return Err(super::webinars::attendee_only_hand());
    }
    if at > 0 && tx.now < u(at) + FLAG_MIN_US {
        return Ok(None);
    }
    let hand_was = f.hand;
    f.muted = p.muted.unwrap_or(f.muted);
    f.camera = p.camera.unwrap_or(f.camera);
    f.screen = p.screen.unwrap_or(f.screen);
    f.hand = p.hand.unwrap_or(f.hand);
    tx.conn.execute(
        "UPDATE call_participants SET muted = ?3, camera = ?4, screen = ?5, hand = ?6, flags_at = ?7
         WHERE call = ?1 AND user = ?2",
        params![id, user, f.muted, f.camera, f.screen, f.hand, i(tx.now)],
    )?;
    if hand_was != f.hand {
        // When the hand went up orders the attendee list (P 9.5.5).
        let ts = if f.hand { i(tx.now) } else { 0 };
        tx.conn.execute(
            "UPDATE call_participants SET hand_ts = ?3 WHERE call = ?1 AND user = ?2",
            params![id, user, ts],
        )?;
        if attendee {
            tx.note_audience(&row.id);
        }
    }
    Ok(Some((row, f, attendee)))
}

pub(crate) fn list_active(conn: &Connection, ws: &str, user: &str) -> Result<Vec<Call>> {
    ops::require_ws_member(conn, ws, user)?;
    let mut st = conn.prepare_cached(&format!(
        "SELECT {COLS} FROM calls c WHERE c.workspace = ?1 AND c.ended IS NULL
         AND EXISTS (SELECT 1 FROM conversation_members m WHERE m.conversation = c.conversation AND m.user = ?2)
         ORDER BY c.started DESC"
    ))?;
    let rows: Vec<CallRow> = st
        .query_map(params![ws, user], call_row)?
        .collect::<std::result::Result<_, _>>()?;
    rows.iter().map(|r| view(conn, r)).collect()
}

pub(crate) fn get(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<Call> {
    ops::require_ws_member(conn, ws, user)?;
    view(conn, &visible(conn, user, id)?)
}

// ---------------------------------------------------------------- hooks

/// A user left or was removed from `conv`: they leave its call and any ring.
pub(crate) fn on_member_dropped(tx: &mut Tx, conv: &str, user: &str) -> Result<()> {
    let active: Option<String> = tx
        .conn
        .query_row(
            "SELECT id FROM calls WHERE conversation = ?1 AND ended IS NULL",
            [conv],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = active else {
        return Ok(());
    };
    let row = find(tx.conn, &id)?.expect("active call row");
    let n = tx.conn.execute(
        "DELETE FROM call_rings WHERE call = ?1 AND user = ?2 AND state = 'ringing'",
        params![id, user],
    )?;
    if n > 0 {
        emit_to(tx, &row, user, "call_ring_cancelled")?;
    }
    leave_row(tx, &row, user)
}

/// A conversation is being deleted: its calls go with it.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, conv: &str) -> Result<()> {
    super::call_guests::on_conversation_deleting(tx, conv)?;
    for t in [
        "call_participants",
        "call_rings",
        "call_roles",
        "call_question_votes",
        "call_questions",
    ] {
        tx.conn.execute(
            &format!(
                "DELETE FROM {t} WHERE call IN (SELECT id FROM calls WHERE conversation = ?1)"
            ),
            [conv],
        )?;
    }
    tx.conn
        .execute("DELETE FROM calls WHERE conversation = ?1", [conv])?;
    Ok(())
}

/// Frames of this module's events.
pub(crate) fn build(conn: &Connection, kind: &str, payload: &Value) -> Result<Option<Event>> {
    let id = payload["call"].as_str().unwrap_or_default();
    let Some(row) = find(conn, id)? else {
        return Ok(None);
    };
    let conversation = row.conversation.clone();
    Ok(match kind {
        "call_started" => Some(Event::CallStarted {
            call: view(conn, &row)?,
        }),
        "call_updated" => Some(Event::CallUpdated {
            call: view(conn, &row)?,
        }),
        "call_ended" => Some(Event::CallEnded {
            conversation,
            call_id: row.id,
            ended: row.ended,
        }),
        // A ring that has been answered or has ended is not worth replaying.
        "call_ring" => {
            let ringing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM call_rings WHERE call = ?1 AND state = 'ringing')",
                [&row.id],
                |r| r.get(0),
            )?;
            (ringing && row.ended.is_none()).then(|| Event::CallRing {
                conversation,
                call_id: row.id.clone(),
                from: row.created_by.clone(),
            })
        }
        "call_ring_cancelled" => Some(Event::CallRingCancelled {
            conversation,
            call_id: row.id,
            from: row.created_by,
        }),
        "call_participant_removed" => Some(Event::CallParticipantRemoved {
            conversation,
            call_id: row.id,
            user: payload["user"].as_str().unwrap_or_default().to_owned(),
            by: payload["by"].as_str().unwrap_or_default().to_owned(),
        }),
        "call_guest_waiting" => {
            let guest = payload["guest"].as_str().unwrap_or_default();
            let waiting: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM call_guests WHERE id = ?1 AND call = ?2 AND state = 'waiting')",
                params![guest, row.id],
                |r| r.get(0),
            )?;
            (waiting && row.ended.is_none()).then(|| Event::CallGuestWaiting {
                call: row.id.clone(),
                guest: guest.to_owned(),
                display_name: payload["display_name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            })
        }
        "call_guest_admitted" => {
            let guest = payload["guest"].as_str().unwrap_or_default();
            let admitted: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM call_guests WHERE id = ?1 AND call = ?2 AND state = 'admitted')",
                params![guest, row.id],
                |r| r.get(0),
            )?;
            (admitted && row.ended.is_none()).then(|| Event::CallGuestAdmitted {
                call: row.id.clone(),
                guest: guest.to_owned(),
            })
        }
        "call_guest_left" => Some(Event::CallGuestLeft {
            call: row.id,
            guest: payload["guest"].as_str().unwrap_or_default().to_owned(),
        }),
        _ => None,
    })
}

impl SqliteStorage {
    pub fn start_call(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        req: StartCall,
        limits: super::webinars::WebinarLimits,
    ) -> Result<Committed<CallJoin>> {
        self.write(|t| start(t, ws, user, conv, req, limits))
    }
    pub fn join_call(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        limits: super::webinars::WebinarLimits,
    ) -> Result<Committed<CallJoin>> {
        self.write(|t| join_by_id(t, ws, user, id, limits))
    }
    pub fn leave_call(&self, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| leave(t, user, id))
    }
    pub fn invite_to_call(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        targets: &[String],
    ) -> Result<Committed<Call>> {
        self.write(|t| invite(t, ws, user, id, targets))
    }
    /// The media server's `media_left` (spec 8.6.3).
    pub fn leave_call_of(&self, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| leave_of(t, user, id))
    }
    /// The media server's `media_empty`.
    pub fn end_call_of(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| end_of(t, id))
    }
    pub fn is_call_participant(&self, user: &str, id: &str) -> Result<bool> {
        self.read(|c| is_participant(c, user, id))
    }
    /// Whether the call exists and has not ended (a guest socket's check
    /// after a conversation or workspace went away).
    pub fn call_is_live(&self, id: &str) -> Result<bool> {
        self.read(|c| is_live(c, id))
    }
    /// The people in the call now.
    pub fn call_participants(&self, id: &str) -> Result<Vec<String>> {
        self.read(|c| active_of(c, id))
    }
    /// Who a reaction in the call goes to (the route checks the caller).
    pub fn call_reaction_audience(&self, ws: &str, user: &str, id: &str) -> Result<Vec<String>> {
        self.read(|c| reaction_audience(c, ws, user, id))
    }
    /// Removes a participant at once, with a leave's effects.
    pub fn remove_call_participant(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        target: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| remove_participant(t, ws, actor, id, target))
    }
    pub fn decline_call(&self, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| decline(t, user, id))
    }
    /// Sets flags; `Some((workspace, conversation, flags, attendee))` when
    /// they should be relayed (an attendee's hand goes to the stage only).
    pub fn set_call_state(
        &self,
        user: &str,
        id: &str,
        p: &PutCallState,
    ) -> Result<Committed<Option<StateChange>>> {
        self.write(|t| {
            Ok(set_state(t, user, id, p)?
                .map(|(row, f, attendee)| (row.workspace, row.conversation, f, attendee)))
        })
    }
    pub fn list_calls(&self, ws: &str, user: &str) -> Result<Vec<Call>> {
        self.read(|c| list_active(c, ws, user))
    }
    pub fn get_call(&self, ws: &str, user: &str, id: &str) -> Result<Call> {
        self.read(|c| get(c, ws, user, id))
    }
    /// The ring deadline of a call (the scheduler).
    pub fn expire_call_ring(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| expire_ring(t, id))
    }
    /// The idle deadline of a call (the scheduler).
    pub fn end_idle_call(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| idle_end(t, id))
    }
    /// Announces a call whose group gained a device (D 6.2).
    pub fn touch_call(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| touch(t, id))
    }
}
