//! Documents (§9.10) and their comments.

use serde::{Deserialize, Serialize};

use crate::{Block, Content, Id, Micros};

/// A document without its content, as listed and as announced by
/// `document_updated`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentSummary {
    pub id: Id,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    pub author: Id,
    #[serde(default)]
    pub created: Micros,
    #[serde(default)]
    pub updated: Micros,
    #[serde(default)]
    pub updated_by: Id,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub can_edit: bool,
    /// The id in permalinks (`/d/{uuid}`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uuid: String,
    /// `author` or `editors`: who may share the document on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_by: Option<String>,
    /// A channel document: `members`, `managers` or `list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
}

/// `GET /documents/{id}`: the summary and the content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    #[serde(flatten)]
    pub summary: DocumentSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// One entry per block of `content`, in the same order (§9.10.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub block_meta: Vec<BlockMeta>,
}

/// The stable id of a block and the revision of the document at which its
/// content last changed (§9.10.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockMeta {
    pub id: Id,
    pub revision: u64,
}

/// `POST /documents`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateDocument {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
}

/// `PATCH /documents/{id}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenameDocument {
    pub title: String,
}

/// `PUT /documents/{id}/content`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PutDocumentContent {
    pub revision: u64,
    pub content: Content,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One operation of `PATCH /documents/{id}/blocks`, tagged by `op`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BlockOp {
    Replace { index: usize, block: Block },
    Insert { index: usize, block: Block },
    Delete { index: usize },
}

/// `PATCH /documents/{id}/blocks`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchDocumentBlocks {
    pub revision: u64,
    pub ops: Vec<BlockOp>,
}

/// One operation of `POST /documents/{id}/ops` (§9.10.1), tagged by `op`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DocOp {
    /// Inserts `block` after the block `after` (the start when absent). `id`
    /// is chosen by the client or, when absent, by the server.
    Insert {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Id>,
        block: Block,
    },
    /// Replaces block `id`, edited from its revision `base`.
    Update { id: Id, base: u64, block: Block },
    /// Deletes block `id`; with `base`, only if it did not change since.
    Delete {
        id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<u64>,
    },
    /// Moves block `id` after the block `after` (the start when absent).
    Move {
        id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Id>,
    },
}

/// `POST /documents/{id}/ops`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostDocumentOps {
    /// The client's id of this batch: a retry with the same id applies once.
    pub op_id: String,
    pub ops: Vec<DocOp>,
}

/// An operation as the server applied it (§9.10.1): ids and places are
/// resolved, an update carries the merged block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AppliedOp {
    Insert {
        id: Id,
        #[serde(default)]
        after: Option<Id>,
        block: Block,
    },
    Update {
        id: Id,
        block: Block,
        /// `true` when the server merged it with a concurrent edit.
        #[serde(default, skip_serializing_if = "crate::is_false")]
        merged: bool,
    },
    Delete {
        id: Id,
    },
    Move {
        id: Id,
        #[serde(default)]
        after: Option<Id>,
    },
}

/// The answer of `POST /documents/{id}/ops`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentOpsResult {
    /// The revision of the document after the batch.
    pub revision: u64,
    pub applied: Vec<AppliedOp>,
    /// `true` when `op_id` had been applied before.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub replayed: bool,
    pub document: DocumentSummary,
}

/// One refused operation in `detail.conflicts` of a `409` (§9.10.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocOpConflict {
    /// Index in the request's `ops`.
    pub index: usize,
    pub id: Id,
    /// `overlap`, `deleted`, `modified` or `stale_base`.
    pub reason: String,
    /// The block as it is now; absent when it was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_revision: Option<u64>,
}

/// `detail` of the `409 conflict` of `POST /documents/{id}/ops`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentOpsConflict {
    /// The current revision of the document.
    pub revision: u64,
    pub conflicts: Vec<DocOpConflict>,
}

/// A share of a standalone document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentShare {
    pub id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    /// Shared with everyone in the workspace (not guests).
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub workspace: bool,
    /// `read` or `edit`.
    pub permission: String,
}

/// `POST /documents/{id}/shares`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateDocumentShare {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    /// Share with everyone in the workspace instead of one person or
    /// conversation.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub workspace: bool,
    pub permission: String,
}

/// `GET` and `PUT /documents/{id}/access`: who may share a document on, and
/// for a channel document who may edit it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocumentAccess {
    /// `author` (the author and admins) or `editors` (anyone who may edit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_by: Option<String>,
    /// A channel document: `members`, `managers` or `list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
    /// With `edit: list`, the named editors (members of the channel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editors: Option<Vec<Id>>,
}

/// A revision in the list of `GET /documents/{id}/revisions`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentRevision {
    pub revision: u64,
    pub author: Id,
    #[serde(default)]
    pub created: Micros,
    #[serde(default)]
    pub size: u64,
}

/// `GET /documents/{id}/revisions/{n}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentRevisionContent {
    #[serde(flatten)]
    pub revision: DocumentRevision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
}

/// `POST /documents/{id}/revisions/{n}/restore`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RestoreRevision {
    /// The current revision.
    pub revision: u64,
}

/// `PUT /documents/{id}/presence`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentPresenceBody {
    /// `viewing`, `editing` or `left`.
    pub state: String,
    /// The block the caret is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<Id>,
}

/// A comment on a document. In a `deleted` event only `id` and `document`
/// are set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentComment {
    pub id: Id,
    pub document: Id,
    #[serde(default)]
    pub author: Id,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Micros>,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<Micros>,
}

/// `POST /documents/{id}/comments`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateDocumentComment {
    pub text: String,
}

/// `PATCH /documents/{id}/comments/{cid}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchDocumentComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
}
