//! The semantic search index: one embedding vector per stored message, per
//! workspace, for the embeddings model that made it. Bounded: only the
//! newest [`VectorScope::cap`] messages with text are indexed, and older
//! vectors are dropped as new messages arrive. A vector made by another
//! model does not count, and the first write under a new model drops them
//! all (a model change rebuilds the index).

use std::sync::Arc;

use domain::MessageId;
use futures::future::BoxFuture;
use settings::WorkspaceKey;

use crate::StoreError;

/// Newest messages per workspace the index holds by default.
pub const VECTOR_CAP: usize = 20_000;

/// Bytes a row costs beyond its vector (ids, model name, key), as the size
/// estimate counts it.
pub const ROW_OVERHEAD_BYTES: u64 = 16;

/// Which index: the embeddings model's name and the workspace's cap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorScope {
    pub model: String,
    pub cap: usize,
}

impl VectorScope {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            cap: VECTOR_CAP,
        }
    }
}

/// A message still to embed, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingText {
    pub id: MessageId,
    pub text: Arc<str>,
    /// Where this row sits in the window, to resume after it.
    pub cursor: PendingCursor,
}

/// A position in the window, newest first: opaque to callers, produced by
/// the store on each [`PendingText`] and handed back to
/// [`VectorIndex::vectors_pending_after`] to continue after that row
/// without revisiting the newer, already indexed ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCursor {
    /// Sort key of the row (a store may leave it 0 when `ts` orders alone).
    pub key: i64,
    pub ts: Arc<str>,
    /// Oldest row of the window when the walk began (`None`: the whole
    /// store is inside it), so later batches need not find it again.
    pub floor: Option<(i64, Arc<str>)>,
}

/// How far a workspace's index got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VectorStats {
    /// Messages with a vector of this model.
    pub indexed: usize,
    /// Messages the index covers when complete (at most the cap).
    pub total: usize,
    /// About how many bytes the index takes in the store.
    pub bytes: u64,
}

impl VectorStats {
    pub fn complete(&self) -> bool {
        self.indexed >= self.total
    }
}

/// A message near the query, with its cosine similarity.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorHit {
    pub id: MessageId,
    pub score: f32,
}

/// The index, kept beside the messages it covers.
pub trait VectorIndex: Send + Sync + 'static {
    /// Up to `limit` messages in the window (the newest `scope.cap` with
    /// text) without a vector of `scope.model`, newest first.
    fn vectors_pending(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        self.vectors_pending_after(ws, scope, limit, None)
    }
    /// Like [`Self::vectors_pending`], but only rows older than `after`
    /// (the cursor of the last row of the previous batch). `None` starts at
    /// the newest.
    fn vectors_pending_after(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
        after: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>>;
    /// Stores vectors of `scope.model`; vectors of any other model are
    /// dropped first, and vectors older than the window after. A message no
    /// longer stored is skipped.
    fn vectors_put(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        rows: Vec<(MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    fn vectors_stats(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, StoreError>>;
    /// Like [`Self::vectors_stats`], counting the vectors of every model:
    /// what [`Self::vectors_clear`] would delete.
    fn vectors_stored(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<VectorStats, StoreError>>;
    /// The `limit` vectors of `scope.model` most similar to `query`, best
    /// first. Brute force over the bounded index, on the store's thread.
    fn vectors_nearest(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        query: Vec<f32>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, StoreError>>;
    /// Removes the workspace's whole index.
    fn vectors_clear(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>>;
}

/// Cosine similarity; 0 for vectors of different lengths or no length.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}

/// Keeps the `limit` best hits, best first.
pub fn keep_best(best: &mut Vec<VectorHit>, hit: VectorHit, limit: usize) {
    if limit == 0 || hit.score.is_nan() {
        return;
    }
    if best.len() == limit && best.last().is_some_and(|w| w.score >= hit.score) {
        return;
    }
    let at = best.partition_point(|b| b.score >= hit.score);
    best.insert(at, hit);
    best.truncate(limit);
}

/// A vector as stored: little-endian `f32`s.
pub fn encode_vector(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn decode_vector(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}
