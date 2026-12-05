//! Documents (protocol 9.10): rich text documents attached to a
//! conversation or shared one by one, with revision-guarded edits.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use parla_protocol::{Content, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::commands::{push, take};
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::state::AppState;
use crate::store::{Created, DocRow, OpsOutcome, Saved, sql};

async fn full(st: &AppState, auth: &Authed, ws: &str, row: Box<DocRow>) -> ApiResult<Json<Value>> {
    let (w, u) = (ws.to_owned(), auth.user().to_owned());
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).document_json(&w, &u, &row))
            .await?,
    ))
}

fn conflict(revision: u64) -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "The document changed since you read it. Fetch it and try again.",
    )
    .with_detail(json!({ "revision": revision }))
}

#[derive(Deserialize)]
pub struct NewDoc {
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: Option<Content>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    template_id: Option<String>,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewDoc>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            let (mut title, mut content) = (req.title.clone(), req.content);
            if let Some(t) = &req.template_id {
                let (tt, tc) = sql(s).document_template(&w2, &u, t)?;
                if title.trim().is_empty() {
                    title = tt;
                }
                content = content.or(Some(tc));
            }
            sql(s).create_document(&w2, &u, &title, content, req.conversation.as_deref())
        })
        .await?
        .value;
    match r {
        Created::Doc(row) => Ok((StatusCode::CREATED, full(&st, &auth, &w, row).await?)),
        Created::Exists(id) => Err(ApiError::new(
            ErrorCode::Conflict,
            "The conversation already has its document.",
        )
        .with_detail(json!({ "document": id }))),
    }
}

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_document(&w, &u, &id))
            .await?,
    ))
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    scope: Option<String>,
    conversation: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_documents(
                &w,
                &u,
                q.scope.as_deref().unwrap_or("mine"),
                q.conversation.as_deref(),
                q.cursor.as_deref(),
                q.limit,
            )
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

#[derive(Deserialize)]
pub struct Rename {
    title: String,
}

pub async fn rename(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Rename>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).rename_document(&w, &u, &id, &req.title)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_document(&w, &u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- sharing

pub async fn shares(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_shares(&w, &u, &id))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|r| r.json()).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
pub struct NewShare {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    workspace: bool,
    permission: String,
}

pub async fn share(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<NewShare>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).share_document(
                &w,
                &u,
                &id,
                req.user.as_deref(),
                req.conversation.as_deref(),
                req.workspace,
                &req.permission,
            )
        })
        .await?
        .value;
    let code = if r.1 {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((code, Json(r.0.json())))
}

pub async fn unshare(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, sid)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).unshare_document(&w, &u, &id, &sid)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- access

pub async fn access(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_document_access(&w, &u, &id))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct AccessBody {
    #[serde(default)]
    share_by: Option<String>,
    #[serde(default)]
    edit: Option<String>,
    #[serde(default)]
    editors: Option<Vec<String>>,
}

pub async fn put_access(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<AccessBody>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_document_access(
                &w,
                &u,
                &id,
                req.share_by.as_deref(),
                req.edit.as_deref(),
                req.editors.as_deref(),
            )
        })
        .await?;
    Ok(Json(r.value))
}

// ---------------------------------------------------------------- editing

#[derive(Deserialize)]
pub struct PutContent {
    revision: u64,
    content: Content,
    #[serde(default)]
    title: Option<String>,
}

pub async fn put_content(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PutContent>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_document_content(
                &w2,
                &u,
                &id,
                req.revision,
                req.content,
                req.title.as_deref(),
            )
        })
        .await?
        .value;
    saved(&st, &auth, &w, r).await
}

async fn saved(st: &AppState, auth: &Authed, w: &str, r: Saved) -> ApiResult<Json<Value>> {
    match r {
        Saved::Doc(row) => full(st, auth, w, row).await,
        Saved::Conflict(rev) => Err(conflict(rev)),
    }
}

#[derive(Deserialize)]
pub struct PatchBlocks {
    revision: u64,
    ops: Vec<Value>,
}

pub async fn patch_blocks(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchBlocks>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_document_blocks(&w2, &u, &id, req.revision, &req.ops)
        })
        .await?
        .value;
    saved(&st, &auth, &w, r).await
}

#[derive(Deserialize)]
pub struct PostOps {
    op_id: String,
    ops: Vec<Value>,
}

/// `POST /documents/{id}/ops`: block operations that merge with concurrent
/// edits (protocol 9.10.1).
pub async fn post_ops(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PostOps>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).apply_document_ops(&w, &u, &id, &req.op_id, &req.ops)
        })
        .await?
        .value;
    match r {
        OpsOutcome::Done {
            revision,
            applied,
            replayed,
            document,
        } => {
            let mut v = json!({ "revision": revision, "applied": applied, "document": document });
            if replayed {
                v["replayed"] = json!(true);
            }
            Ok(Json(v))
        }
        OpsOutcome::Conflict {
            revision,
            conflicts,
        } => Err(ApiError::new(
            ErrorCode::Conflict,
            "Some blocks changed since you read them. Apply the current blocks and try again.",
        )
        .with_detail(json!({ "revision": revision, "conflicts": conflicts }))),
    }
}

#[derive(Deserialize, Default)]
pub struct PageQuery {
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn revisions(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<PageQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_revisions(&w, &u, &id, q.cursor.as_deref(), q.limit)
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

pub async fn revision(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, n)): P<(String, String, u64)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_revision(&w, &u, &id, n))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct Restore {
    revision: u64,
}

pub async fn restore(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, n)): P<(String, String, u64)>,
    Body(req): Body<Restore>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).restore_revision(&w2, &u, &id, n, req.revision)
        })
        .await?
        .value;
    saved(&st, &auth, &w, r).await
}

// ---------------------------------------------------------------- presence

#[derive(Deserialize)]
pub struct PresenceBody {
    state: String,
    #[serde(default)]
    block: Option<String>,
}

pub async fn presence(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PresenceBody>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    // The limit comes first and is the user's, so a caller cannot make the
    // server do the work of finding readers over and over.
    if !matches!(req.state.as_str(), "viewing" | "editing" | "left") {
        return Err(ApiError::field(
            "state",
            "The state is viewing, editing or left.",
        ));
    }
    if req
        .block
        .as_deref()
        .is_some_and(|b| !crate::store::valid_block_id(b))
    {
        return Err(ApiError::field("block", "The block is a block id."));
    }
    take(&st, &auth.org.org_id, "docpresence", &u, 1, 1.0)?;
    let (w2, u2, id2) = (w.clone(), u.clone(), id.clone());
    let readers = st
        .read(&auth.org, move |s| sql(s).document_readers(&w2, &u2, &id2))
        .await?;
    let mut frame =
        json!({ "type": "document_presence", "document": id, "user": u, "state": req.state });
    if let Some(b) = &req.block {
        frame["block"] = json!(b);
    }
    for r in readers.into_iter().filter(|r| *r != u) {
        push(&st, &auth.org.org_id, &w, &r, frame.clone());
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- comments

#[derive(Deserialize, Default)]
pub struct CommentQuery {
    cursor: Option<String>,
    limit: Option<u32>,
    resolved: Option<bool>,
}

pub async fn comments(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<CommentQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_document_comments(&w, &u, &id, q.resolved, q.cursor.as_deref(), q.limit)
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

#[derive(Deserialize)]
pub struct NewComment {
    text: String,
    /// People the comment names (a list of user ids; text is never parsed).
    #[serde(default)]
    mentions: Vec<String>,
}

pub async fn add_comment(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<NewComment>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).add_document_comment(&w, &u, &id, &req.text, &req.mentions)
        })
        .await?
        .value;
    Ok((StatusCode::CREATED, Json(v)))
}

#[derive(Deserialize)]
pub struct CommentPatch {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    resolved: Option<bool>,
    #[serde(default)]
    mentions: Option<Vec<String>>,
}

pub async fn patch_comment(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, cid)): P<(String, String, String)>,
    Body(req): Body<CommentPatch>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "docwrite", auth.user(), 100, 20.0)?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).update_document_comment(
                &w,
                &u,
                &id,
                &cid,
                req.text.as_deref(),
                req.resolved,
                req.mentions.as_deref(),
            )
        })
        .await?
        .value;
    Ok(Json(v))
}

pub async fn delete_comment(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, cid)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_document_comment(&w, &u, &id, &cid)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- search

#[derive(Deserialize, Default)]
pub struct SearchQuery {
    q: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn search(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<SearchQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let text = q.q.unwrap_or_default();
    if text.trim().is_empty() {
        return Err(ApiError::field("q", "q is required."));
    }
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).search_documents(&w, &u, &text, q.cursor.as_deref(), q.limit)
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/documents", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/documents/{id}",
            get(get_one).patch(rename).delete(delete),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/shares",
            get(shares).post(share),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/shares/{sid}",
            axum::routing::delete(unshare),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/access",
            get(access).put(put_access),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/content",
            put(put_content),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/blocks",
            axum::routing::patch(patch_blocks),
        )
        .route("/v1/workspaces/{w}/documents/{id}/ops", post(post_ops))
        .route(
            "/v1/workspaces/{w}/documents/{id}/revisions",
            get(revisions),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/revisions/{n}",
            get(revision),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/revisions/{n}/restore",
            post(restore),
        )
        .route("/v1/workspaces/{w}/documents/{id}/presence", put(presence))
        .route(
            "/v1/workspaces/{w}/documents/{id}/comments",
            get(comments).post(add_comment),
        )
        .route(
            "/v1/workspaces/{w}/documents/{id}/comments/{cid}",
            axum::routing::patch(patch_comment).delete(delete_comment),
        )
        .route("/v1/workspaces/{w}/search/documents", get(search))
}
