//! A message as a stored row and back: the key, the index fields and the
//! columns (the same ones, and the same blobs through `store::rows`, as the
//! SQLite store's `messages` table).

use std::sync::Arc;

use domain::{
    ClientMsgId, ConversationId, DeliveryState, ExtCodec, ExtKind, Message, MessageId, MessageTs,
    UserId,
};
use js_sys::Array;
use settings::WorkspaceKey;
use store::StoreError;
use wasm_bindgen::{JsCast, JsValue};

use crate::js::{self, Read, Row};

type Codec = Arc<dyn ExtCodec>;

/// Numeric sort key (`secs * 1e6 + micros`) matching `MessageTs` ordering for
/// well-formed timestamps; unparsable text sorts first (0) and then by its text.
pub fn ts_key(ts: &MessageTs) -> f64 {
    let s: &str = &ts.0;
    let (secs, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if secs.is_empty() || !digits(secs) || !digits(frac) || frac.len() > 6 {
        return 0.0;
    }
    let Ok(secs) = secs.parse::<u64>() else {
        return 0.0;
    };
    let micros: u64 = format!("{frac:0<6}").parse().unwrap_or(0);
    secs.saturating_mul(1_000_000).saturating_add(micros) as f64
}

/// The canonical text a timestamp is stored under, so spellings that compare
/// equal (`1.5` and `1.500000`) are one row.
pub fn ts_text(ts: &MessageTs) -> String {
    ts.normalized().0.to_string()
}

pub fn mts(s: String) -> MessageTs {
    MessageTs(Arc::from(s))
}

/// `[p, w, conversation, ts_key, ts]`.
pub fn msg_key(ws: &WorkspaceKey, conversation: &str, ts: &MessageTs) -> Array {
    js::key(
        ws,
        [js::s(conversation), js::n(ts_key(ts)), js::s(&ts_text(ts))],
    )
}

/// The last two key parts of a message at `ts`.
pub fn ts_parts(ts: &MessageTs) -> [JsValue; 2] {
    [js::n(ts_key(ts)), js::s(&ts_text(ts))]
}

/// A thread reply that is not shown in the channel window.
pub fn hidden_in_channel(m: &Message) -> bool {
    !m.broadcast && m.thread_root.as_ref().is_some_and(|r| *r != m.id.ts)
}

/// The span (in `ts_key` units, microseconds) before the newest message of a
/// workspace inside which a message is put in the token index: one year.
pub const INDEX_WINDOW: f64 = 365.0 * 86_400.0 * 1_000_000.0;

/// How far past the clock the newest message counts for the index window: a day
/// (`ts_key` units, microseconds).
pub const FUTURE_MARGIN: f64 = 86_400.0 * 1_000_000.0;

/// Puts `row` in the token index (`tok`) or, when `tokens` is `None`, marks it
/// `ux` so the search walks it. Replaces whatever either field held.
pub fn set_index(
    row: &JsValue,
    ws: &WorkspaceKey,
    tokens: Option<Vec<String>>,
) -> Result<(), StoreError> {
    let r = Read(row);
    let (conv, ts, tk) = (r.str("c")?, r.str("t")?, r.num("tk")?);
    for f in [js::F_TOKENS, js::F_UNINDEXED] {
        let _ = js_sys::Reflect::delete_property(row.unchecked_ref::<js_sys::Object>(), &js::s(f));
    }
    let set = |f: &str, v: &JsValue| {
        let _ = js_sys::Reflect::set(row, &js::s(f), v);
    };
    match tokens {
        Some(toks) => {
            let entries: Array = toks
                .iter()
                .map(|t| {
                    JsValue::from(js::key(ws, [js::s(t), js::n(tk), js::s(&ts), js::s(&conv)]))
                })
                .collect();
            set(js::F_TOKENS, &entries);
        }
        None => set(
            js::F_UNINDEXED,
            &js::key(ws, [js::n(tk), js::s(&ts), js::s(&conv)]),
        ),
    }
    Ok(())
}

/// The row of `m` in `conversation`; `indexed` is false for a message older
/// than the index window.
pub fn encode(
    ws: &WorkspaceKey,
    codec: &Codec,
    conversation: &ConversationId,
    m: &Message,
    indexed: bool,
) -> Result<JsValue, StoreError> {
    let conv: &str = &conversation.0;
    let key = msg_key(ws, conv, &m.id.ts);
    let files = store::rows::encode_files(&m.files, codec)?;
    let r = Row::new();
    r.set(js::F_KEY, &key)
        .str("c", conv)
        .str("t", &ts_text(&m.id.ts))
        .num("tk", ts_key(&m.id.ts))
        .opt_str("tt", m.thread_root.as_ref().map(ts_text).as_deref())
        .flag("bc", m.broadcast)
        .flag("nt", m.notice)
        .opt_str("au", m.author.as_ref().map(|a| &*a.0))
        .str("tx", &m.text)
        .str("pl", &m.plain)
        .bytes("me", store::rows::encode_mentions(&m.mentions)?.as_deref())
        .bytes("fi", files.as_deref())
        .bytes(
            "re",
            store::rows::encode_reactions(&m.reactions)?.as_deref(),
        )
        .int("rc", i64::from(m.reply_count))
        .opt_str("lr", m.latest_reply.as_ref().map(ts_text).as_deref())
        .bytes("ru", store::rows::encode_users(&m.reply_users)?.as_deref())
        .opt_str("ed", m.edited.as_ref().map(ts_text).as_deref())
        .opt_str("cm", m.client_msg_id.as_ref().map(|c| &*c.0))
        .bytes(
            "ex",
            store::rows::encode_ext(codec, ExtKind::Message, &m.ext).as_deref(),
        );
    // Index fields: a row without one is not in that index.
    if !hidden_in_channel(m) {
        r.set(js::F_SHOWN, &key);
    }
    if let Some(root) = &m.thread_root {
        r.set(
            js::F_THREAD,
            &js::key(
                ws,
                [js::s(conv), js::s(&ts_text(root))]
                    .into_iter()
                    .chain(ts_parts(&m.id.ts)),
            ),
        );
    }
    if files.is_some() {
        r.set(js::F_FILES, &key);
    }
    let ids: Array = m
        .files
        .iter()
        .map(|f| JsValue::from(js::key(ws, [js::s(&f.id.0)])))
        .collect();
    if ids.length() > 0 {
        r.set(js::F_FILE_ID, &ids);
    }
    r.set(
        js::F_RECENT,
        &js::key(ws, ts_parts(&m.id.ts).into_iter().chain([js::s(conv)])),
    );
    let row = r.value();
    set_index(
        &row,
        ws,
        indexed
            .then(|| crate::search::index_tokens(&m.plain))
            .flatten(),
    )?;
    Ok(row)
}

pub fn decode(v: &JsValue, codec: &Codec) -> Result<Message, StoreError> {
    let r = Read(v);
    let optional_ts = |f: &str| r.opt_str(f).map(mts);
    Ok(Message {
        id: MessageId {
            conversation: ConversationId(Arc::from(r.str("c")?)),
            ts: mts(r.str("t")?),
        },
        author: r.opt_str("au").map(|a| UserId(Arc::from(a))),
        text: Arc::from(r.str("tx")?),
        thread_root: optional_ts("tt"),
        reply_count: r.count("rc"),
        edited: optional_ts("ed"),
        client_msg_id: r.opt_str("cm").map(|c| ClientMsgId(Arc::from(c))),
        state: DeliveryState::Delivered,
        ext: store::rows::decode_ext(codec, ExtKind::Message, r.bytes("ex")),
        plain: Arc::from(r.str("pl")?),
        mentions: store::rows::decode_mentions(r.bytes("me"))?,
        reactions: store::rows::decode_reactions(r.bytes("re"))?,
        files: store::rows::decode_files(r.bytes("fi"), codec)?,
        latest_reply: optional_ts("lr"),
        reply_users: store::rows::decode_users(r.bytes("ru"))?,
        broadcast: r.flag("bc"),
        pinned: false,
        saved: false,
        notice: r.flag("nt"),
        // Ephemeral messages are never stored.
        ephemeral: false,
    })
}
