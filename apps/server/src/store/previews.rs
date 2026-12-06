//! Link-preview storage: cards beside messages, the workspace
//! switch and the image index. The fetching lives in `crate::previews`.

use std::collections::{BTreeMap, HashSet};

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Block, Content, Inline, Message, MessageKind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// What is stored for a link.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredCard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// The server URL of the proxied image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// A permalink to a message of this organisation: the card is built at
    /// read time, per viewer, from the message with this uuid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal: Option<String>,
}

/// What the worker has to do for a message.
#[derive(Clone, Debug, Default)]
pub struct PreviewPlan {
    /// Links of the message that get a card, in order, at most the limit.
    pub urls: Vec<String>,
    /// Those without a stored result yet.
    pub todo: Vec<String>,
    /// Stored results for links the message no longer has.
    pub stale: bool,
}

/// An image row.
#[derive(Clone, Debug)]
pub struct PreviewImage {
    pub sha256: String,
    pub mime: String,
    pub size: u64,
}

/// Links of rich text, in order, without duplicates: `link` inlines and bare
/// `http(s)://` words in text. Code blocks are skipped.
pub fn links_of(content: &Content, max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    fn push(out: &mut Vec<String>, url: &str) {
        let lower = url.to_ascii_lowercase();
        if (lower.starts_with("http://") || lower.starts_with("https://"))
            && !out.iter().any(|x| x == url)
        {
            out.push(url.to_owned());
        }
    }
    fn inlines(out: &mut Vec<String>, v: &[Inline]) {
        for n in v {
            match n {
                Inline::Link {
                    url,
                    inlines: inner,
                } => {
                    push(out, url);
                    // The link text is not scanned again: it usually repeats the url.
                    let _ = inner;
                }
                Inline::Text { text, style } if !style.code => {
                    for w in text.split(|c: char| c.is_whitespace()) {
                        let w = w.trim_matches(|c: char| "<>()[]{}\"'.,;:!?".contains(c));
                        let l = w.to_ascii_lowercase();
                        if l.starts_with("http://") || l.starts_with("https://") {
                            push(out, w);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    fn blocks(out: &mut Vec<String>, v: &[Block]) {
        for b in v {
            match b {
                Block::Paragraph { inlines: n } | Block::Heading { inlines: n, .. } => {
                    inlines(out, n)
                }
                Block::Quote { blocks: inner } => blocks(out, inner),
                Block::List { items, .. } => items.iter().for_each(|it| inlines(out, &it.inlines)),
                Block::Table { rows, .. } => rows.iter().flatten().for_each(|c| inlines(out, c)),
                _ => {}
            }
        }
    }
    blocks(&mut out, &content.blocks);
    out.truncate(max);
    out
}

/// Whether previews are on for the workspace (the default).
fn enabled(conn: &Connection, ws: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT enabled FROM preview_settings WHERE workspace = ?1",
            [ws],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(true))
}

/// Appends the cards of `msgs` (all in `conv`) to their content. Internal
/// permalinks are resolved for `viewer`: the card appears only when the viewer
/// can read the target message.
pub(crate) fn fill_cards(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    msgs: &mut [Message],
) -> Result<()> {
    let live = || {
        msgs.iter()
            .filter(|m| m.kind != MessageKind::Deleted && m.content.is_some())
    };
    let (Some(lo), Some(hi)) = (live().map(|m| m.ts).min(), live().map(|m| m.ts).max()) else {
        return Ok(());
    };
    let mut by_ts: BTreeMap<u64, Vec<(String, String)>> = BTreeMap::new();
    let mut st = conn.prepare_cached(
        "SELECT ts, url, card_json FROM link_cards
         WHERE conversation = ?1 AND ts BETWEEN ?2 AND ?3 AND hidden = 0 AND card_json IS NOT NULL
         ORDER BY ts, pos",
    )?;
    for r in st.query_map(params![conv, i(lo), i(hi)], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (ts, url, json) = r?;
        by_ts.entry(u(ts)).or_default().push((url, json));
    }
    if by_ts.is_empty() {
        return Ok(());
    }
    let wanted: Vec<String> = by_ts
        .values()
        .flatten()
        .filter_map(|(_, json)| serde_json::from_str::<StoredCard>(json).ok()?.internal)
        .collect();
    let internal = internal_cards(conn, viewer, &wanted)?;
    for m in msgs.iter_mut() {
        let Some(rows) = by_ts.get(&m.ts) else {
            continue;
        };
        let Some(content) = m.content.as_mut() else {
            continue;
        };
        for (url, json) in rows {
            let Ok(card) = serde_json::from_str::<StoredCard>(json) else {
                continue;
            };
            let block = match &card.internal {
                Some(uuid) => internal.get(uuid).map(|c| c.block(url)),
                None => Some(Block::Card {
                    title: card.title,
                    url: url.clone(),
                    description: card.description,
                    image_url: card.image_url,
                    site: card.site,
                }),
            };
            if let Some(b) = block {
                content.blocks.push(b);
            }
        }
    }
    Ok(())
}

/// uuid, workspace, conversation, text, deleted, channel name, author name.
type QuotedRow = (
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    Option<String>,
);

/// What a quoted-message card shows.
struct Quoted {
    title: Option<String>,
    description: Option<String>,
    site: Option<String>,
}

impl Quoted {
    fn block(&self, url: &str) -> Block {
        Block::Card {
            title: self.title.clone(),
            url: url.to_owned(),
            description: self.description.clone(),
            image_url: None,
            site: self.site.clone(),
        }
    }
}

/// The quoted-message cards for permalinks, by message uuid. A uuid is absent
/// when the viewer may not read the target (or it is gone). One statement for
/// any number of cards, plus the readability check of each distinct
/// conversation.
fn internal_cards(
    conn: &Connection,
    viewer: &str,
    uuids: &[String],
) -> Result<BTreeMap<String, Quoted>> {
    let mut out = BTreeMap::new();
    if uuids.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; uuids.len()].join(",");
    let mut st = conn.prepare(&format!(
        "SELECT m.uuid, c.workspace, m.conversation, m.text, m.deleted, c.name, u.display_name
         FROM messages m JOIN conversations c ON c.id = m.conversation
         LEFT JOIN users u ON u.id = m.author
         WHERE m.uuid IN ({marks})"
    ))?;
    let rows: Vec<QuotedRow> = st
        .query_map(crate::store::db::params_from_iter(uuids.iter()), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut readable: std::collections::HashMap<String, bool> = Default::default();
    for (uuid, ws, conv, text, deleted, channel, name) in rows {
        if deleted {
            continue;
        }
        let can = *readable
            .entry(conv.clone())
            .or_insert_with(|| ops::require_read(conn, &ws, viewer, &conv).is_ok());
        if !can {
            continue;
        }
        let excerpt: String = text.chars().take(280).collect();
        out.insert(
            uuid,
            Quoted {
                title: name,
                description: Some(excerpt).filter(|e| !e.is_empty()),
                site: channel.map(|c| format!("#{c}")),
            },
        );
    }
    // What is not a message may be a document or a list the viewer reads.
    for uuid in uuids {
        if out.contains_key(uuid) {
            continue;
        }
        if let Some((_, _, title)) = super::documents::by_uuid(conn, viewer, uuid)? {
            out.insert(
                uuid.clone(),
                Quoted {
                    title: Some(title),
                    description: None,
                    site: Some("Document".into()),
                },
            );
        } else if let Some((_, _, title, n)) = super::lists::card_of(conn, viewer, uuid)? {
            out.insert(
                uuid.clone(),
                Quoted {
                    title: Some(title),
                    description: Some(if n == 1 {
                        "1 row".to_owned()
                    } else {
                        format!("{n} rows")
                    }),
                    site: Some("List".into()),
                },
            );
        }
    }
    Ok(out)
}

pub(super) fn message_links(
    conn: &Connection,
    conv: &str,
    ts: u64,
    max: usize,
) -> Result<Option<(Vec<String>, Option<String>)>> {
    let row: Option<(Option<String>, bool, String, Option<String>)> = conn
        .query_row(
            "SELECT content_json, deleted, kind, author FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((json, deleted, kind, author)) = row else {
        return Ok(None);
    };
    if deleted || (kind != "user" && kind != "webhook") {
        return Ok(None);
    }
    let content: Option<Content> = json.and_then(|j| serde_json::from_str(&j).ok());
    Ok(content.map(|c| (links_of(&c, max), author)))
}

impl SqliteStorage {
    /// What to fetch for a message; `None` when previews are off or the
    /// message is gone or has no links and no stale cards.
    pub fn preview_plan(
        &self,
        ws: &str,
        conv: &str,
        ts: u64,
        max_links: usize,
    ) -> Result<Option<PreviewPlan>> {
        self.read(|c| {
            if !enabled(c, ws)? {
                return Ok(None);
            }
            // Links an app attached a preview to count as the message's too,
            // so they are not taken for stale.
            let Some((all, _)) =
                message_links(c, conv, ts, max_links.max(super::app_events::MAX_APP_LINKS))?
            else {
                return Ok(None);
            };
            let urls: Vec<String> = all.iter().take(max_links).cloned().collect();
            let mut have = HashSet::new();
            let mut st =
                c.prepare_cached("SELECT url FROM link_cards WHERE conversation = ?1 AND ts = ?2")?;
            for r in st.query_map(params![conv, i(ts)], |r| r.get::<_, String>(0))? {
                have.insert(r?);
            }
            let todo: Vec<String> = urls
                .iter()
                .filter(|x| !have.contains(*x))
                .cloned()
                .collect();
            let stale = have.iter().any(|h| !all.contains(h));
            if todo.is_empty() && !stale {
                return Ok(None);
            }
            Ok(Some(PreviewPlan { urls, todo, stale }))
        })
    }

    /// Stores the results of a fetch round (`None` records "no card") and drops
    /// the rows of links the message no longer has. Appends `message_updated`
    /// only when what the viewers see changed.
    pub fn preview_attach(
        &self,
        ws: &str,
        conv: &str,
        ts: u64,
        urls: &[String],
        results: &[(String, Option<StoredCard>)],
    ) -> Result<Committed<()>> {
        self.write(|tx| {
            // The message may have been deleted or edited meanwhile.
            let Some((now_urls, _)) = message_links(tx.conn, conv, ts, urls.len().max(super::app_events::MAX_APP_LINKS))? else {
                return Ok(());
            };
            let mut changed = false;
            for (n, (url, card)) in results.iter().enumerate() {
                if !now_urls.contains(url) {
                    continue;
                }
                let json = card.as_ref().map(serde_json::to_string).transpose()?;
                let added = tx.conn.execute(
                    "INSERT OR IGNORE INTO link_cards (conversation, ts, url, pos, card_json, hidden, fetched)
                     VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                    params![conv, i(ts), url, n as i64, json, i(tx.now)],
                )?;
                if added > 0 && card.is_some() {
                    changed = true;
                }
            }
            let mut stale = vec![];
            {
                let mut st = tx.conn.prepare_cached(
                    "SELECT url, card_json IS NOT NULL AND hidden = 0 FROM link_cards WHERE conversation = ?1 AND ts = ?2",
                )?;
                for r in st.query_map(params![conv, i(ts)], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
                })? {
                    let (url, visible) = r?;
                    if !now_urls.contains(&url) {
                        stale.push((url, visible));
                    }
                }
            }
            for (url, visible) in stale {
                tx.conn.execute(
                    "DELETE FROM link_cards WHERE conversation = ?1 AND ts = ?2 AND url = ?3",
                    params![conv, i(ts), url],
                )?;
                changed |= visible;
            }
            if changed {
                updated(tx, ws, conv, ts)?;
            }
            Ok(())
        })
    }

    /// Removes one card (by link) or all of a message's cards from view, and
    /// keeps the rows so the links are not fetched again. The author or an
    /// admin only (`allowed` is decided by the caller from the role).
    pub fn preview_hide(
        &self,
        ws: &str,
        user: &str,
        is_admin: bool,
        conv: &str,
        ts: u64,
        url: Option<&str>,
    ) -> Result<Committed<()>> {
        self.write(|tx| {
            ops::require_member(tx.conn, ws, user, conv)?;
            let author: Option<Option<String>> = tx
                .conn
                .query_row(
                    "SELECT author FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
                    params![conv, i(ts)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(author) = author else {
                return Err(StoreError::NotFound("message".into()));
            };
            if author.as_deref() != Some(user) && !is_admin {
                return Err(StoreError::Forbidden(
                    "only the author or an admin can remove a preview".into(),
                ));
            }
            let n = match url {
                Some(url) => tx.conn.execute(
                    "UPDATE link_cards SET hidden = 1 WHERE conversation = ?1 AND ts = ?2 AND url = ?3 AND hidden = 0",
                    params![conv, i(ts), url],
                )?,
                None => tx.conn.execute(
                    "UPDATE link_cards SET hidden = 1 WHERE conversation = ?1 AND ts = ?2 AND hidden = 0",
                    params![conv, i(ts)],
                )?,
            };
            if n > 0 {
                updated(tx, ws, conv, ts)?;
            }
            Ok(())
        })
    }

    pub fn previews_enabled(&self, ws: &str) -> Result<bool> {
        self.read(|c| enabled(c, ws))
    }

    pub fn set_previews_enabled(&self, ws: &str, on: bool) -> Result<()> {
        self.write(|tx| {
            ops::workspace_info(tx.conn, ws)?;
            tx.conn.execute(
                "INSERT INTO preview_settings (workspace, enabled) VALUES (?1, ?2)
                 ON CONFLICT(workspace) DO UPDATE SET enabled = ?2",
                params![ws, on],
            )?;
            Ok(())
        })
        .map(|_| ())
    }

    /// Records an image, and returns the blobs beyond `keep` newest ones that
    /// the caller should delete from the blob store.
    pub fn preview_image_record(&self, img: &PreviewImage, keep: usize) -> Result<Vec<String>> {
        self.write(|tx| {
            tx.conn.execute(
                "INSERT OR IGNORE INTO preview_images (sha256, mime, size, created) VALUES (?1, ?2, ?3, ?4)",
                params![img.sha256, img.mime, i(img.size), i(tx.now)],
            )?;
            let mut st = tx.conn.prepare_cached(
                "SELECT sha256 FROM preview_images
                 WHERE NOT EXISTS (SELECT 1 FROM link_cards c
                                   WHERE c.hidden = 0 AND c.card_json IS NOT NULL
                                     AND json_extract(c.card_json, '$.image_url')
                                         LIKE '%/previews/' || preview_images.sha256 || '%')
                 ORDER BY created DESC, sha256 LIMIT -1 OFFSET ?1",
            )?;
            let old: Vec<String> = st
                .query_map([keep as i64], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            drop(st);
            for k in &old {
                tx.conn
                    .execute("DELETE FROM preview_images WHERE sha256 = ?1", [k])?;
            }
            Ok(old)
        })
        .map(|c| c.value)
    }

    /// Whether `user` can read a conversation of `ws` that shows a card with
    /// this image.
    pub fn preview_image_readable(&self, ws: &str, user: &str, sha: &str) -> Result<bool> {
        self.read(|c| {
            let convs: Vec<String> = {
                let mut st = c.prepare_cached(
                    "SELECT DISTINCT conversation FROM link_cards
                     WHERE hidden = 0 AND card_json IS NOT NULL
                       AND json_extract(card_json, '$.image_url') LIKE '%/previews/' || ?1 || '%'",
                )?;
                st.query_map([sha], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            Ok(convs
                .iter()
                .any(|conv| ops::require_read(c, ws, user, conv).is_ok()))
        })
    }

    pub fn preview_image(&self, sha: &str) -> Result<Option<PreviewImage>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT sha256, mime, size FROM preview_images WHERE sha256 = ?1",
                [sha],
                |r| {
                    Ok(PreviewImage {
                        sha256: r.get(0)?,
                        mime: r.get(1)?,
                        size: u(r.get(2)?),
                    })
                },
            )
            .optional()?)
        })
    }

    /// Conversation id and workspace of the message with this uuid, for the
    /// internal-permalink check at fetch time.
    /// Whether a live message, document or list has this permalink id. It
    /// says nothing about who may read it: that is decided per reader.
    pub fn link_target_exists(&self, uuid: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE uuid = ?1 AND deleted = 0)
                     OR EXISTS(SELECT 1 FROM documents WHERE uuid = ?1)
                     OR EXISTS(SELECT 1 FROM lists WHERE uuid = ?1)",
                [uuid],
                |r| r.get(0),
            )?)
        })
    }
}

fn updated(tx: &mut Tx, ws: &str, conv: &str, ts: u64) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_updated",
        json!({ "conversation": conv, "ts": ts }),
    )
}
