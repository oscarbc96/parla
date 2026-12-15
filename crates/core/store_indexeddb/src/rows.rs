//! The rows of every store but `messages`: one `encode` and one `decode` each.

use std::path::PathBuf;
use std::sync::Arc;

use domain::{
    ClientMsgId, ComposedText, Conversation, ConversationId, ConversationKind, ConversationPrefs,
    DraftKey, EmojiRef, ExtCodec, ExtKind, LocalSchedule, LocalScheduleState, Member, NotifyExtras,
    NotifyLevel, OutboxItem, Reminder, ReminderId, ReminderLink, ScheduleId, Upload, UploadSource,
    UserGroup, UserId,
};
use js_sys::Array;
use settings::WorkspaceKey;
use store::StoreError;
use wasm_bindgen::{JsCast, JsValue};

use crate::js::{self, Read, Row};
use crate::messages::{mts, ts_text};

type Codec = Arc<dyn ExtCodec>;

fn kind_to_int(k: ConversationKind) -> i64 {
    match k {
        ConversationKind::Channel => 0,
        ConversationKind::PrivateChannel => 1,
        ConversationKind::Direct => 2,
        ConversationKind::Group => 3,
    }
}

fn kind_from_int(i: i64) -> ConversationKind {
    match i {
        1 => ConversationKind::PrivateChannel,
        2 => ConversationKind::Direct,
        3 => ConversationKind::Group,
        _ => ConversationKind::Channel,
    }
}

// ------------------------------------------------------------ conversations

pub fn conversation_key(ws: &WorkspaceKey, id: &str) -> Array {
    js::key(ws, [js::s(id)])
}

pub fn encode_conversation(ws: &WorkspaceKey, codec: &Codec, c: &Conversation) -> JsValue {
    Row::new()
        .set(js::F_KEY, &conversation_key(ws, &c.id.0))
        .str("id", &c.id.0)
        .int("kd", kind_to_int(c.kind))
        .str("nm", &c.name)
        .opt_str("pe", c.peer.as_ref().map(|p| &*p.0))
        .flag("mb", c.is_member)
        .flag("ar", c.is_archived)
        .flag("mu", c.is_muted)
        .opt_str("lr", c.last_read.as_ref().map(ts_text).as_deref())
        .opt_str("la", c.latest.as_ref().map(ts_text).as_deref())
        .flag("un", c.unread)
        .int("mn", i64::from(c.mentions))
        .int("tm", i64::from(c.thread_mentions))
        .bytes(
            "ex",
            store::rows::encode_ext(codec, ExtKind::Conversation, &c.ext).as_deref(),
        )
        .str("pt", &c.participants.join("\n"))
        .str("tp", &c.topic)
        .opt_int("mc", c.member_count.map(i64::from))
        .flag("op", c.is_open)
        .str("pp", &c.purpose)
        .flag("xt", c.external)
        .value()
}

pub fn decode_conversation(v: &JsValue, codec: &Codec) -> Result<Conversation, StoreError> {
    let r = Read(v);
    Ok(Conversation {
        id: ConversationId(Arc::from(r.str("id")?)),
        kind: kind_from_int(r.int("kd")?),
        name: Arc::from(r.str("nm")?),
        peer: r.opt_str("pe").map(|p| UserId(Arc::from(p))),
        is_member: r.flag("mb"),
        is_archived: r.flag("ar"),
        is_open: r.opt_int("op").is_none_or(|v| v != 0),
        is_muted: r.flag("mu"),
        last_read: r.opt_str("lr").map(mts),
        latest: r.opt_str("la").map(mts),
        unread: r.flag("un"),
        mentions: r.count("mn"),
        thread_mentions: r.count("tm"),
        participants: r
            .opt_str("pt")
            .filter(|p| !p.is_empty())
            .map(|p| p.split('\n').map(Arc::<str>::from).collect())
            .unwrap_or_else(|| Arc::from([])),
        member_ids: Arc::from([]),
        topic: r.opt_str("tp").map(Arc::<str>::from).unwrap_or_default(),
        member_count: r.opt_int("mc").map(|v| u32::try_from(v).unwrap_or(0)),
        purpose: r.opt_str("pp").map(Arc::<str>::from).unwrap_or_default(),
        external: r.flag("xt"),
        ext: store::rows::decode_ext(codec, ExtKind::Conversation, r.bytes("ex")),
    })
}

// ------------------------------------------------------------------ members

pub fn encode_member(ws: &WorkspaceKey, codec: &Codec, m: &Member) -> JsValue {
    Row::new()
        .set(js::F_KEY, &js::key(ws, [js::s(&m.id.0)]))
        .str("id", &m.id.0)
        .str("dn", &m.display_name)
        .str("rn", &m.real_name)
        .str("hd", &m.handle)
        .flag("bt", m.is_bot)
        .flag("dl", m.deleted)
        .opt_str("ti", m.title.as_deref())
        .opt_str("tz", m.tz.as_deref())
        .opt_str(
            "av",
            m.avatar
                .as_ref()
                .map(|a| store::rows::encode_avatar(&a.row))
                .as_deref(),
        )
        .opt_str(
            "al",
            m.avatar
                .as_ref()
                .map(|a| store::rows::encode_avatar(&a.large))
                .as_deref(),
        )
        .flag("xt", m.external)
        .opt_str("og", m.org.as_deref())
        .bytes(
            "ex",
            store::rows::encode_ext(codec, ExtKind::Member, &m.ext).as_deref(),
        )
        .value()
}

pub fn decode_member(v: &JsValue, codec: &Codec) -> Result<Member, StoreError> {
    let r = Read(v);
    let text = |f: &str| Arc::<str>::from(r.opt_str(f).unwrap_or_default());
    let image = |f: &str| r.opt_str(f).and_then(|v| store::rows::decode_avatar(&v));
    Ok(Member {
        id: UserId(Arc::from(r.str("id")?)),
        display_name: text("dn"),
        real_name: text("rn"),
        handle: text("hd"),
        is_bot: r.flag("bt"),
        deleted: r.flag("dl"),
        status: None,
        title: r.opt_str("ti").map(Arc::from),
        tz: r.opt_str("tz").map(Arc::from),
        avatar: domain::Avatar::new(image("av"), image("al")),
        external: r.flag("xt"),
        org: r.opt_str("og").map(Arc::from),
        ext: store::rows::decode_ext(codec, ExtKind::Member, r.bytes("ex")),
    })
}

// ------------------------------------------------------------------- outbox

pub fn outbox_key(ws: &WorkspaceKey, id: &str) -> Array {
    js::key(ws, [js::s(id)])
}

pub fn encode_outbox(ws: &WorkspaceKey, item: &OutboxItem) -> Result<JsValue, StoreError> {
    Ok(Row::new()
        .set(js::F_KEY, &outbox_key(ws, &item.id.0))
        .set(
            js::F_ORDER,
            &js::key(ws, [js::i(item.created_ms), js::s(&item.id.0)]),
        )
        .str("id", &item.id.0)
        .str("cv", &item.conversation.0)
        .opt_str("tt", item.thread.as_ref().map(|t| &*t.0))
        .flag("bc", item.broadcast)
        .str("tx", &item.text)
        .int("cr", item.created_ms)
        .int("at", i64::from(item.attempts))
        .bytes("st", Some(&store::rows::encode_outbox_state(&item.state)?))
        .value())
}

pub fn decode_outbox(v: &JsValue) -> Result<OutboxItem, StoreError> {
    let r = Read(v);
    Ok(OutboxItem {
        id: ClientMsgId(Arc::from(r.str("id")?)),
        conversation: ConversationId(Arc::from(r.str("cv")?)),
        thread: r.opt_str("tt").map(mts),
        broadcast: r.flag("bc"),
        text: Arc::from(r.str("tx")?),
        created_ms: r.int("cr")?,
        attempts: r.count("at"),
        state: store::rows::decode_outbox_state(r.bytes("st"))?,
    })
}

// ------------------------------------------------------------------- drafts

pub fn draft_key(ws: &WorkspaceKey, key: &DraftKey) -> Array {
    js::key(
        ws,
        [
            js::s(&key.conversation.0),
            js::s(&key.thread.as_ref().map_or_else(String::new, ts_text)),
        ],
    )
}

pub fn encode_draft(
    ws: &WorkspaceKey,
    key: &DraftKey,
    body: &ComposedText,
    edited: i64,
) -> JsValue {
    Row::new()
        .set(js::F_KEY, &draft_key(ws, key))
        .str("cv", &key.conversation.0)
        .str("th", &key.thread.as_ref().map_or_else(String::new, ts_text))
        .str("bd", &body.text)
        .opt_str("sp", domain::spans_to_json(&body.spans).as_deref())
        .int("ed", edited)
        .value()
}

pub fn decode_draft(v: &JsValue) -> Result<store::Draft, StoreError> {
    let r = Read(v);
    let thread = r.str("th")?;
    let body = r.str("bd")?;
    let spans = r
        .opt_str("sp")
        .map(|j| domain::spans_from_json(&j, &body))
        .unwrap_or_default();
    Ok((
        DraftKey {
            conversation: ConversationId(Arc::from(r.str("cv")?)),
            thread: (!thread.is_empty()).then(|| mts(thread)),
        },
        ComposedText::new(&body, spans),
        r.int("ed")?,
    ))
}

// ---------------------------------------------------------------- schedules

pub fn schedule_key(ws: &WorkspaceKey, id: &str) -> Array {
    js::key(ws, [js::s(id)])
}

pub fn encode_schedule(ws: &WorkspaceKey, l: &LocalSchedule) -> Result<JsValue, StoreError> {
    // Only files on disk are kept: in-memory content is not written to the row.
    let files = Array::new();
    for u in &l.files {
        let path = u
            .path()
            .ok_or_else(|| StoreError::Other("a scheduled upload must be a file on disk".into()))?;
        files.push(
            &Row::new()
                .str("p", &path.to_string_lossy())
                .str("n", &u.name)
                .str("m", &u.mime)
                .num("s", u.size as f64)
                .opt_str("f", u.filetype.as_deref())
                .value(),
        );
    }
    let (state, error) = match &l.state {
        LocalScheduleState::Pending => (0, None),
        LocalScheduleState::Sending => (1, None),
        LocalScheduleState::Failed(e) => (2, Some(e.as_str())),
    };
    Ok(Row::new()
        .set(js::F_KEY, &schedule_key(ws, &l.id.0))
        .set(
            js::F_ORDER,
            &js::key(ws, [js::i(l.post_at), js::s(&l.id.0)]),
        )
        .str("id", &l.id.0)
        .str("cv", &l.conversation.0)
        .opt_str("tt", l.thread.as_ref().map(|t| &*t.0))
        .str("tx", &l.text)
        .set("fs", &files)
        .int("pa", l.post_at)
        .int("cr", l.created_ms)
        .int("st", state)
        .opt_str("er", error)
        .value())
}

pub fn decode_schedule(v: &JsValue) -> Result<LocalSchedule, StoreError> {
    let r = Read(v);
    let files = r
        .array("fs")
        .map(|a| {
            a.iter()
                .map(|f| {
                    let f = Read(&f);
                    Ok(Upload {
                        source: UploadSource::Path(PathBuf::from(f.str("p")?)),
                        name: Arc::from(f.str("n")?),
                        mime: Arc::from(f.str("m")?),
                        size: f.int("s")?.max(0) as u64,
                        filetype: f.opt_str("f").map(Arc::from),
                        clip: None,
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(LocalSchedule {
        id: ScheduleId(Arc::from(r.str("id")?)),
        conversation: ConversationId(Arc::from(r.str("cv")?)),
        thread: r.opt_str("tt").map(mts),
        text: Arc::from(r.str("tx")?),
        files,
        post_at: r.int("pa")?,
        created_ms: r.int("cr")?,
        state: match r.opt_int("st") {
            Some(1) => LocalScheduleState::Sending,
            Some(2) => LocalScheduleState::Failed(r.opt_str("er").unwrap_or_default()),
            _ => LocalScheduleState::Pending,
        },
    })
}

// ---------------------------------------------------------------- reminders

pub fn reminder_key(ws: &WorkspaceKey, id: &str) -> Array {
    js::key(ws, [js::s(id)])
}

pub fn encode_reminder(ws: &WorkspaceKey, r: &Reminder) -> JsValue {
    let link = r.link.as_ref();
    Row::new()
        .set(js::F_KEY, &reminder_key(ws, &r.id.0))
        // By due time, none last, then id.
        .set(
            js::F_ORDER,
            &js::key(
                ws,
                [
                    js::i(i64::from(r.due.is_none())),
                    js::i(r.due.unwrap_or(0)),
                    js::s(&r.id.0),
                ],
            ),
        )
        .str("id", &r.id.0)
        .str("tx", &r.text)
        .opt_int("du", r.due)
        .flag("rc", r.recurring)
        .flag("cp", r.completed)
        .str("fu", &r.for_user.0)
        .flag("fi", r.fired)
        .int("iv", r.interval_secs)
        .opt_str("lc", link.map(|l| &*l.message.conversation.0))
        .opt_str("lt", link.map(|l| &*l.message.ts.0))
        .opt_str("la", link.and_then(|l| l.author.as_ref()).map(|u| &*u.0))
        .opt_str("le", link.map(|l| &*l.excerpt))
        .opt_int("sn", r.snoozed_until)
        .value()
}

pub fn decode_reminder(v: &JsValue) -> Result<Reminder, StoreError> {
    let r = Read(v);
    let link = match (r.opt_str("lc"), r.opt_str("lt")) {
        (Some(c), Some(t)) => Some(ReminderLink {
            message: domain::MessageId {
                conversation: ConversationId(Arc::from(c)),
                ts: domain::MessageTs(Arc::from(t)),
            },
            author: r.opt_str("la").map(|a| UserId(Arc::from(a))),
            excerpt: Arc::from(r.opt_str("le").unwrap_or_default()),
        }),
        _ => None,
    };
    Ok(Reminder {
        id: ReminderId(Arc::from(r.str("id")?)),
        text: Arc::from(r.str("tx")?),
        due: r.opt_int("du"),
        recurring: r.flag("rc"),
        completed: r.flag("cp"),
        for_user: UserId(Arc::from(r.str("fu")?)),
        fired: r.flag("fi"),
        interval_secs: r.opt_int("iv").unwrap_or(0),
        link,
        snoozed_until: r.opt_int("sn"),
    })
}

// -------------------------------------------------------------------- emoji

pub fn emoji_key(ws: &WorkspaceKey, shortcode: &str) -> Array {
    js::key(ws, [js::s(shortcode)])
}

pub fn encode_emoji(ws: &WorkspaceKey, e: &EmojiRef, at_ms: i64) -> JsValue {
    Row::new()
        .set(js::F_KEY, &emoji_key(ws, &e.shortcode))
        // Most recent first, then by shortcode.
        .set(
            js::F_ORDER,
            &js::key(ws, [js::i(-at_ms), js::s(&e.shortcode)]),
        )
        .str("sc", &e.shortcode)
        .opt_str("un", e.unicode.as_deref())
        .opt_int("sk", e.skin_tone.map(i64::from))
        .int("ms", at_ms)
        .value()
}

pub fn decode_emoji(v: &JsValue) -> Result<EmojiRef, StoreError> {
    let r = Read(v);
    Ok(EmojiRef {
        shortcode: Arc::from(r.str("sc")?),
        unicode: r.opt_str("un").map(Arc::from),
        skin_tone: r.opt_int("sk").and_then(|t| u8::try_from(t).ok()),
    })
}

// ----------------------------------------------------------------- searches

pub fn search_key(ws: &WorkspaceKey, query: &str) -> Array {
    js::key(ws, [js::s(query)])
}

pub fn encode_search(ws: &WorkspaceKey, query: &str, at_ms: i64) -> JsValue {
    Row::new()
        .set(js::F_KEY, &search_key(ws, query))
        // Most recent first, then by text.
        .set(js::F_ORDER, &js::key(ws, [js::i(-at_ms), js::s(query)]))
        .str("q", query)
        .int("ms", at_ms)
        .value()
}

pub fn decode_search(v: &JsValue) -> Result<Arc<str>, StoreError> {
    Ok(Arc::from(Read(v).str("q")?))
}

// ------------------------------------------------------------- user groups

pub fn encode_user_group(ws: &WorkspaceKey, g: &UserGroup) -> JsValue {
    Row::new()
        .set(js::F_KEY, &js::key(ws, [js::s(&g.handle), js::s(&g.id)]))
        .str("id", &g.id)
        .str("hd", &g.handle)
        .str("nm", &g.name)
        .int("mc", i64::from(g.member_count))
        .flag("mb", g.is_member)
        .str("ds", &g.description)
        .value()
}

pub fn decode_user_group(v: &JsValue) -> Result<UserGroup, StoreError> {
    let r = Read(v);
    Ok(UserGroup {
        id: Arc::from(r.str("id")?),
        handle: Arc::from(r.str("hd")?),
        name: Arc::from(r.str("nm")?),
        member_count: r.count("mc"),
        is_member: r.flag("mb"),
        description: Arc::from(r.opt_str("ds").unwrap_or_default()),
    })
}

// -------------------------------------------------------------------- local

/// The kinds of the `local` store.
pub const LOCAL_PREFS: &str = "prefs";
pub const LOCAL_EXTRAS: &str = "extras";
pub const LOCAL_STARRED: &str = "starred";
pub const LOCAL_PREVIEWS_COLLAPSED: &str = "previews_collapsed";
pub const LOCAL_COLLAPSED: &str = "collapsed";
pub const LOCAL_LAST_OPEN: &str = "last_open";
pub const LOCAL_DRAFTS_SYNCED: &str = "drafts_synced";

pub fn local_key(ws: &WorkspaceKey, kind: &str, name: &str) -> Array {
    js::key(ws, [js::s(kind), js::s(name)])
}

/// A row of the `local` store: the name is part of the key, the rest are the
/// kind's fields.
pub fn local_row(ws: &WorkspaceKey, kind: &str, name: &str) -> Row {
    let row = Row::new();
    row.set(js::F_KEY, &local_key(ws, kind, name))
        .str("nm", name);
    row
}

fn level_code(l: NotifyLevel) -> i64 {
    match l {
        NotifyLevel::Default => 0,
        NotifyLevel::All => 1,
        NotifyLevel::Mentions => 2,
        NotifyLevel::Nothing => 3,
    }
}

fn level_from(code: i64) -> NotifyLevel {
    match code {
        1 => NotifyLevel::All,
        2 => NotifyLevel::Mentions,
        3 => NotifyLevel::Nothing,
        _ => NotifyLevel::Default,
    }
}

pub fn encode_prefs(ws: &WorkspaceKey, c: &ConversationId, p: ConversationPrefs) -> JsValue {
    local_row(ws, LOCAL_PREFS, &c.0)
        .int("lv", level_code(p.level))
        .flag("mu", p.muted)
        .value()
}

pub fn decode_prefs(v: &JsValue) -> Result<(ConversationId, ConversationPrefs), StoreError> {
    let r = Read(v);
    Ok((
        ConversationId(Arc::from(r.str("nm")?)),
        ConversationPrefs {
            level: level_from(r.opt_int("lv").unwrap_or(0)),
            muted: r.flag("mu"),
        },
    ))
}

pub fn encode_extras(ws: &WorkspaceKey, c: &ConversationId, e: NotifyExtras) -> JsValue {
    local_row(ws, LOCAL_EXTRAS, &c.0)
        .flag("to", e.threads_off)
        .flag("so", e.sound_off)
        .opt_int("mu", e.mute_until)
        .value()
}

pub fn decode_extras(v: &JsValue) -> Result<(ConversationId, NotifyExtras), StoreError> {
    let r = Read(v);
    Ok((
        ConversationId(Arc::from(r.str("nm")?)),
        NotifyExtras {
            threads_off: r.flag("to"),
            sound_off: r.flag("so"),
            mute_until: r.opt_int("mu"),
        },
    ))
}

/// Silences the unused-import lint for `JsCast` where `unchecked_into` is not used.
#[allow(dead_code)]
fn _cast(v: JsValue) -> Array {
    v.unchecked_into()
}
