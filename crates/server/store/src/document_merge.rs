//! Concurrent edits of documents (protocol 9.10.1): block-level operations
//! with stable block ids, a revision per block and a word-level three-way
//! merge of two edits of one block. The functions here are pure; the storage
//! half is in `documents.rs`.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use parla_protocol::{AppliedOp, Block, Content, DocOp, DocOpConflict};
use serde::{Deserialize, Serialize};
// `Algorithm::RawMyers` is the plain shortest edit script (what `Myers` was before
// similar 3, which added output-changing heuristics to `Myers`): merges stay as they were.
use similar::{Algorithm, DiffOp, capture_diff_slices, capture_diff_slices_deadline};

use super::clock::new_id;
use super::error::{Result, StoreError};

/// Characters in a block id.
const MAX_ID: usize = 64;

/// Largest block (as JSON, bytes) a word-level merge is tried on. Bigger
/// blocks that two people changed answer the `overlap` conflict with the
/// current block: the merge runs while the writer lock is held.
pub const MAX_MERGE_BYTES: usize = 32 * 1024;
/// Most tokens of one side of a word-level merge.
pub const MAX_MERGE_TOKENS: usize = 4096;
/// Time all merges of one batch may take together. A merge still running
/// when it is spent is given up as an `overlap` conflict.
pub const MERGE_BUDGET: Duration = Duration::from_millis(250);
/// Time all block pairings of one whole-body replace may take.
const REWRITE_BUDGET: Duration = Duration::from_millis(100);
/// A changed block keeps the id of an old block at least this similar.
const SIMILAR: f64 = 0.5;
/// Old blocks looked at, ahead of the cursor, for one changed block.
const LOOKAHEAD: usize = 3;
/// Characters of a block compared when pairing changed blocks.
const SIM_CHARS: usize = 2048;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// The stable id of a block and the document revision at which its content
/// last changed. Stored as a JSON array parallel to the content's blocks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    pub revision: u64,
}

/// A block with its identity.
#[derive(Clone, Debug)]
pub struct Entry {
    pub meta: Meta,
    pub block: Block,
}

pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// The meta of a stored document: the stored array, or, for a document that
/// has none yet (or whose array does not fit its content), ids derived from
/// the positions (`l0`, `l1`, ...) at `revision`. A derived array is
/// persisted unchanged by the first write, so ids stay stable.
pub fn meta_for(stored: &str, blocks: usize, revision: u64) -> Vec<Meta> {
    if let Ok(m) = serde_json::from_str::<Vec<Meta>>(stored)
        && m.len() == blocks
    {
        return m;
    }
    (0..blocks)
        .map(|i| Meta {
            id: format!("l{i}"),
            revision,
        })
        .collect()
}

pub fn meta_json(meta: &[Meta]) -> String {
    serde_json::to_string(meta).unwrap_or_default()
}

pub fn fresh_meta(blocks: usize, revision: u64) -> Vec<Meta> {
    (0..blocks)
        .map(|_| Meta {
            id: new_id("blk_"),
            revision,
        })
        .collect()
}

pub fn entries(meta: Vec<Meta>, content: Content) -> Vec<Entry> {
    meta.into_iter()
        .zip(content.blocks)
        .map(|(meta, block)| Entry { meta, block })
        .collect()
}

pub fn split(entries: Vec<Entry>) -> (Vec<Meta>, Content) {
    let mut metas = Vec::with_capacity(entries.len());
    let mut blocks = Vec::with_capacity(entries.len());
    for e in entries {
        metas.push(e.meta);
        blocks.push(e.block);
    }
    (metas, Content { blocks })
}

fn text(b: &Block) -> String {
    serde_json::to_string(b).unwrap_or_default()
}

/// The type and the text leaves of a block, for telling an edited block from
/// a different one.
fn leaves(b: &Block) -> (String, Vec<char>) {
    fn walk(v: &serde_json::Value, out: &mut String) {
        match v {
            serde_json::Value::String(s) => {
                out.push_str(s);
                out.push('\u{1}');
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            serde_json::Value::Object(o) => o
                .iter()
                .filter(|(k, _)| k.as_str() != "type")
                .for_each(|(_, x)| walk(x, out)),
            _ => {}
        }
    }
    let v = serde_json::to_value(b).unwrap_or_default();
    let mut s = String::new();
    walk(&v, &mut s);
    (
        v["type"].as_str().unwrap_or("").to_owned(),
        s.chars().take(SIM_CHARS).collect(),
    )
}

/// Share of the characters two blocks have in common (0 to 1); 0 once the
/// `deadline` has passed.
fn similarity(a: &[char], b: &[char], deadline: Instant) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() || Instant::now() >= deadline {
        return 0.0;
    }
    let same: usize = capture_diff_slices_deadline(Algorithm::RawMyers, a, b, Some(deadline))
        .iter()
        .map(|op| match op {
            DiffOp::Equal { len, .. } => *len,
            _ => 0,
        })
        .sum();
    if Instant::now() >= deadline {
        return 0.0;
    }
    2.0 * same as f64 / (a.len() + b.len()) as f64
}

/// The meta after replacing the whole content: blocks equal to an old block
/// keep its id and revision (equal blocks pair in order, so identical blocks
/// never swap). A changed block keeps the id of the old block it is an edit
/// of, with `revision`: in a changed stretch of equal length they pair in
/// order, otherwise a new block takes the id of a later, similar old block of
/// the same type. Anything else is new, so a concurrent edit or delete of an
/// old block never lands on a block that is not an edit of it.
pub fn rewrite_meta(old: &[Entry], new: &Content, revision: u64) -> Vec<Meta> {
    let a: Vec<String> = old.iter().map(|e| text(&e.block)).collect();
    let b: Vec<String> = new.blocks.iter().map(text).collect();
    let fresh = |revision| Meta {
        id: new_id("blk_"),
        revision,
    };
    let deadline = Instant::now() + REWRITE_BUDGET;
    let mut out = Vec::with_capacity(b.len());
    for op in capture_diff_slices(Algorithm::RawMyers, &a, &b) {
        match op {
            DiffOp::Equal { old_index, len, .. } => {
                out.extend(
                    old[old_index..old_index + len]
                        .iter()
                        .map(|e| e.meta.clone()),
                );
            }
            DiffOp::Delete { .. } => {}
            DiffOp::Insert { new_len, .. } => out.extend((0..new_len).map(|_| fresh(revision))),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let edited = |o: usize| Meta {
                    id: old[o].meta.id.clone(),
                    revision,
                };
                if old_len == new_len {
                    out.extend((0..new_len).map(|k| edited(old_index + k)));
                    continue;
                }
                let mut next = old_index;
                let end = old_index + old_len;
                for k in 0..new_len {
                    let (ty, cs) = leaves(&new.blocks[new_index + k]);
                    let mut best: Option<(usize, f64)> = None;
                    let last = end.min(next + LOOKAHEAD);
                    for (o, e) in old.iter().enumerate().take(last).skip(next) {
                        let (oty, ocs) = leaves(&e.block);
                        if oty != ty {
                            continue;
                        }
                        let sim = similarity(&ocs, &cs, deadline);
                        if sim >= SIMILAR && best.is_none_or(|(_, s)| sim > s) {
                            best = Some((o, sim));
                        }
                    }
                    match best {
                        Some((o, _)) => {
                            out.push(edited(o));
                            next = o + 1;
                        }
                        None => out.push(fresh(revision)),
                    }
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- three-way merge

/// Splits compact JSON into words, runs of blanks and single marks.
fn tokens(s: &str) -> Vec<&str> {
    #[derive(PartialEq, Clone, Copy)]
    enum K {
        Word,
        Blank,
        Mark,
    }
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            K::Word
        } else if c.is_whitespace() {
            K::Blank
        } else {
            K::Mark
        }
    };
    let mut out = vec![];
    let mut start = 0;
    let mut prev: Option<K> = None;
    for (i, c) in s.char_indices() {
        let k = kind(c);
        if let Some(p) = prev
            && (p == K::Mark || p != k)
        {
            out.push(&s[start..i]);
            start = i;
        }
        prev = Some(k);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// A change of the base token range `start..end` to `with`.
#[derive(Clone, PartialEq)]
struct Hunk<'a> {
    start: usize,
    end: usize,
    with: Vec<&'a str>,
}

fn hunks<'a>(base: &[&'a str], other: &[&'a str], deadline: Instant) -> Option<Vec<Hunk<'a>>> {
    let ops = capture_diff_slices_deadline(Algorithm::RawMyers, base, other, Some(deadline));
    // A diff cut short by the deadline is only a coarse replacement: refuse it.
    if Instant::now() >= deadline {
        return None;
    }
    Some(
        ops.into_iter()
            .filter_map(|op| match op {
                DiffOp::Equal { .. } => None,
                DiffOp::Delete {
                    old_index, old_len, ..
                } => Some(Hunk {
                    start: old_index,
                    end: old_index + old_len,
                    with: vec![],
                }),
                DiffOp::Insert {
                    old_index,
                    new_index,
                    new_len,
                } => Some(Hunk {
                    start: old_index,
                    end: old_index,
                    with: other[new_index..new_index + new_len].to_vec(),
                }),
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => Some(Hunk {
                    start: old_index,
                    end: old_index + old_len,
                    with: other[new_index..new_index + new_len].to_vec(),
                }),
            })
            .collect(),
    )
}

/// Merges two edits of the same base. `None` when they touch the same
/// stretch of text differently, when a text is over [`MAX_MERGE_BYTES`] or
/// [`MAX_MERGE_TOKENS`], or when the diff outlasts `deadline` (the caller
/// reports a conflict).
pub fn merge_text(base: &str, ours: &str, theirs: &str, deadline: Instant) -> Option<String> {
    if ours == theirs || theirs == base {
        return Some(ours.to_owned());
    }
    if ours == base {
        return Some(theirs.to_owned());
    }
    if [base, ours, theirs]
        .iter()
        .any(|t| t.len() > MAX_MERGE_BYTES)
    {
        return None;
    }
    let (bt, ot, tt) = (tokens(base), tokens(ours), tokens(theirs));
    if [&bt, &ot, &tt].iter().any(|t| t.len() > MAX_MERGE_TOKENS) {
        return None;
    }
    let (a, b) = (hunks(&bt, &ot, deadline)?, hunks(&bt, &tt, deadline)?);
    let (mut i, mut j, mut pos) = (0, 0, 0);
    let mut out = String::new();
    let mut apply = |h: &Hunk, pos: &mut usize| {
        out.extend(bt[*pos..h.start].iter().copied());
        out.extend(h.with.iter().copied());
        *pos = h.end;
    };
    loop {
        match (a.get(i), b.get(j)) {
            (None, None) => break,
            (Some(x), None) => {
                apply(x, &mut pos);
                i += 1;
            }
            (None, Some(y)) => {
                apply(y, &mut pos);
                j += 1;
            }
            (Some(x), Some(y)) => {
                if x == y {
                    apply(x, &mut pos);
                    i += 1;
                    j += 1;
                } else if x.end < y.start {
                    apply(x, &mut pos);
                    i += 1;
                } else if y.end < x.start {
                    apply(y, &mut pos);
                    j += 1;
                } else {
                    return None;
                }
            }
        }
    }
    out.extend(bt[pos..].iter().copied());
    Some(out)
}

/// The merge of two edits of a block, `None` on overlap or when the result
/// is not a block any more.
pub fn merge_blocks(
    base: &Block,
    ours: &Block,
    theirs: &Block,
    deadline: Instant,
) -> Option<Block> {
    let merged = merge_text(&text(base), &text(ours), &text(theirs), deadline)?;
    serde_json::from_str(&merged).ok()
}

// ---------------------------------------------------------------- applying a batch

/// What applying a batch came to.
pub enum Applied {
    Done(Vec<AppliedOp>),
    Conflicts(Vec<DocOpConflict>),
}

fn index_of(entries: &[Entry], id: &str) -> Option<usize> {
    entries.iter().position(|e| e.meta.id == id)
}

/// The position after block `after` (the start for `None`); a missing anchor
/// puts the block at the end. Also the id the block really follows.
fn place(entries: &[Entry], after: Option<&str>) -> (usize, Option<String>) {
    let at = match after {
        None => 0,
        Some(a) => index_of(entries, a).map_or(entries.len(), |p| p + 1),
    };
    (at, at.checked_sub(1).map(|p| entries[p].meta.id.clone()))
}

/// Applies `ops` in order to `entries` as revision `revision`. Nothing is
/// returned half done: when any operation conflicts the caller discards
/// `entries`. `base_block(rev, id)` is block `id` as the document had it at
/// revision `rev`, when that revision is still kept.
pub fn apply(
    entries: &mut Vec<Entry>,
    ops: Vec<DocOp>,
    revision: u64,
    base_block: &mut dyn FnMut(u64, &str) -> Result<Option<Block>>,
) -> Result<Applied> {
    let mut applied = vec![];
    let mut conflicts = vec![];
    // Blocks this batch made or changed: later operations on them need no base.
    let mut touched: HashSet<String> = HashSet::new();
    // One time budget for every merge of the batch.
    let deadline = Instant::now() + MERGE_BUDGET;
    for (index, op) in ops.into_iter().enumerate() {
        let mut conflict = |id: &str, reason: &str, e: Option<&Entry>| {
            conflicts.push(DocOpConflict {
                index,
                id: id.to_owned(),
                reason: reason.to_owned(),
                current: e.map(|e| e.block.clone()),
                block_revision: e.map(|e| e.meta.revision),
            });
        };
        match op {
            DocOp::Insert { id, after, block } => {
                let id = match id {
                    Some(id) if valid_id(&id) => id,
                    Some(_) => return Err(bad("a block id is 1 to 64 letters, digits and _-.:")),
                    None => new_id("blk_"),
                };
                if index_of(entries, &id).is_some() {
                    return Err(bad("a block with that id exists"));
                }
                let (at, prev) = place(entries, after.as_deref());
                entries.insert(
                    at,
                    Entry {
                        meta: Meta {
                            id: id.clone(),
                            revision,
                        },
                        block: block.clone(),
                    },
                );
                touched.insert(id.clone());
                applied.push(AppliedOp::Insert {
                    id,
                    after: prev,
                    block,
                });
            }
            DocOp::Update { id, base, block } => {
                let Some(p) = index_of(entries, &id) else {
                    conflict(&id, "deleted", None);
                    continue;
                };
                let cur = entries[p].meta.revision;
                let fresh = touched.contains(&id);
                if base > cur && !fresh {
                    return Err(bad("base is newer than the block"));
                }
                let (result, merged) = if fresh || base == cur {
                    (block, false)
                } else {
                    match base_block(base, &id)? {
                        None => {
                            conflict(&id, "stale_base", Some(&entries[p]));
                            continue;
                        }
                        Some(b0) => match merge_blocks(&b0, &entries[p].block, &block, deadline) {
                            Some(m) => (m, true),
                            None => {
                                conflict(&id, "overlap", Some(&entries[p]));
                                continue;
                            }
                        },
                    }
                };
                entries[p].block = result.clone();
                entries[p].meta.revision = revision;
                touched.insert(id.clone());
                applied.push(AppliedOp::Update {
                    id,
                    block: result,
                    merged,
                });
            }
            DocOp::Delete { id, base } => {
                let Some(p) = index_of(entries, &id) else {
                    continue;
                };
                if let Some(b) = base
                    && b != entries[p].meta.revision
                    && !touched.contains(&id)
                {
                    conflict(&id, "modified", Some(&entries[p]));
                    continue;
                }
                entries.remove(p);
                touched.remove(&id);
                applied.push(AppliedOp::Delete { id });
            }
            DocOp::Move { id, after } => {
                let Some(p) = index_of(entries, &id) else {
                    conflict(&id, "deleted", None);
                    continue;
                };
                if after.as_deref() == Some(id.as_str()) {
                    return Err(bad("a block cannot follow itself"));
                }
                let e = entries.remove(p);
                let (at, prev) = place(entries, after.as_deref());
                entries.insert(at, e);
                applied.push(AppliedOp::Move { id, after: prev });
            }
        }
    }
    Ok(if conflicts.is_empty() {
        Applied::Done(applied)
    } else {
        Applied::Conflicts(conflicts)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn small_edits_merge_and_overlaps_do_not() {
        let m = merge_text("a b c", "A b c", "a b C", soon());
        assert_eq!(m.as_deref(), Some("A b C"));
        assert_eq!(merge_text("a b c", "a X c", "a Y c", soon()), None);
    }

    #[test]
    fn too_many_tokens_or_bytes_are_not_merged() {
        let base = "+-".repeat(MAX_MERGE_TOKENS);
        let (ours, theirs) = (format!("{base}x"), format!("y{base}"));
        assert!(base.len() <= MAX_MERGE_BYTES);
        assert_eq!(merge_text(&base, &ours, &theirs, soon()), None);
        let base = "word ".repeat(MAX_MERGE_BYTES / 4);
        let (ours, theirs) = (format!("{base}x"), format!("y{base}"));
        assert_eq!(merge_text(&base, &ours, &theirs, soon()), None);
    }

    #[test]
    fn a_spent_deadline_gives_the_merge_up() {
        let past = Instant::now() - Duration::from_millis(1);
        assert_eq!(merge_text("a b c", "A b c", "a b C", past), None);
    }
}
