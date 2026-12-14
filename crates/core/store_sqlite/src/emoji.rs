//! Recently used emoji and recent searches.

use std::sync::Arc;

use domain::EmojiRef;
use rusqlite::{Connection, params};
use store::StoreError;

use crate::err::other as db;

pub(crate) fn recent_emoji(c: &Connection, limit: usize) -> Result<Vec<EmojiRef>, StoreError> {
    let mut st = c
        .prepare_cached(
            "SELECT shortcode, unicode, skin_tone FROM recent_emoji \
             ORDER BY used_ms DESC, shortcode LIMIT ?1",
        )
        .map_err(db)?;
    let mut rows = st
        .query([i64::try_from(limit).unwrap_or(i64::MAX)])
        .map_err(db)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(db)? {
        out.push(EmojiRef {
            shortcode: Arc::from(r.get::<_, String>(0).map_err(db)?),
            unicode: r.get::<_, Option<String>>(1).map_err(db)?.map(Arc::from),
            skin_tone: r
                .get::<_, Option<i64>>(2)
                .map_err(db)?
                .and_then(|t| u8::try_from(t).ok()),
        });
    }
    Ok(out)
}

pub(crate) fn emoji_used(c: &Connection, e: &EmojiRef, at_ms: i64) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO recent_emoji (shortcode, unicode, skin_tone, used_ms) \
         VALUES (?1,?2,?3,?4) \
         ON CONFLICT (shortcode) DO UPDATE SET unicode = excluded.unicode, \
         skin_tone = excluded.skin_tone, used_ms = excluded.used_ms",
        params![
            &*e.shortcode,
            e.unicode.as_deref(),
            e.skin_tone.map(i64::from),
            at_ms
        ],
    )
    .map_err(db)?;
    c.execute(
        "DELETE FROM recent_emoji WHERE shortcode NOT IN \
         (SELECT shortcode FROM recent_emoji ORDER BY used_ms DESC, shortcode LIMIT ?1)",
        [store::RECENT_EMOJI_CAP as i64],
    )
    .map_err(db)?;
    Ok(())
}

pub(crate) fn recent_searches(c: &Connection, limit: usize) -> Result<Vec<Arc<str>>, StoreError> {
    let mut st = c
        .prepare_cached("SELECT query FROM recent_searches ORDER BY used_ms DESC, query LIMIT ?1")
        .map_err(db)?;
    let mut rows = st
        .query([i64::try_from(limit).unwrap_or(i64::MAX)])
        .map_err(db)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(db)? {
        out.push(Arc::from(r.get::<_, String>(0).map_err(db)?));
    }
    Ok(out)
}

pub(crate) fn search_used(c: &Connection, query: &str, at_ms: i64) -> Result<(), StoreError> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(());
    }
    c.execute(
        "INSERT INTO recent_searches (query, used_ms) VALUES (?1,?2) \
         ON CONFLICT (query) DO UPDATE SET used_ms = excluded.used_ms",
        params![query, at_ms],
    )
    .map_err(db)?;
    c.execute(
        "DELETE FROM recent_searches WHERE query NOT IN \
         (SELECT query FROM recent_searches ORDER BY used_ms DESC, query LIMIT ?1)",
        [store::RECENT_SEARCH_CAP as i64],
    )
    .map_err(db)?;
    Ok(())
}

pub(crate) fn clear_recent_searches(c: &Connection) -> Result<(), StoreError> {
    c.execute("DELETE FROM recent_searches", []).map_err(db)?;
    Ok(())
}
