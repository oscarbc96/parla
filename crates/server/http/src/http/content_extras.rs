//! Clips, snippets, public file links, polls, templates, bookmark folders,
//! call notes and admin analytics (protocol 9.40).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post, put};
use parla_server_ext::{Actor, HookContext, MessageChange, NewAction, Outcome};
use protocol::{ErrorCode, File, Message, PostMessage};
use serde::Deserialize;
use serde_json::{Value, json};

use super::commands::take;
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body_, OrgOnly, P, Q};
use super::files::{Rng, blob_err, disposition, parse_range, quote_etag, security};
use crate::blob::media;
use crate::blob::{BlobPut, body_of};
use crate::services::policy;
use crate::state::AppState;
use crate::store::{FileBlob, NewPoll, files_of, sql};

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/snippets", post(snippet_create))
        .route("/v1/workspaces/{w}/snippets/{f}", put(snippet_update))
        .route("/v1/workspaces/{w}/files/{f}/transcript", put(transcript))
        .route(
            "/v1/workspaces/{w}/files/{f}/public-link",
            put(link_put).get(link_get).delete(link_delete),
        )
        .route("/public/files/{token}", get(public_file))
        .route("/public/files", get(not_listed))
        .route("/public/files/", get(not_listed))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/polls",
            post(poll_create),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/polls/{ts}/vote",
            put(poll_vote).delete(poll_retract),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/polls/{ts}/close",
            post(poll_close),
        )
        .route(
            "/v1/workspaces/{w}/templates",
            get(tpl_list).post(tpl_create),
        )
        .route(
            "/v1/workspaces/{w}/templates/{id}",
            get(tpl_get).patch(tpl_patch).delete(tpl_delete),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/bookmark-folders",
            get(folder_list).post(folder_create),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/bookmark-folders/{id}",
            axum::routing::patch(folder_patch).delete(folder_delete),
        )
        .route("/v1/workspaces/{w}/calls/{id}/notes", get(call_notes))
        .route("/v1/workspaces/{w}/admin/analytics", get(analytics))
}

fn limit(st: &AppState, kind: &str, auth: &Authed) -> ApiResult<()> {
    take(st, &auth.org.org_id, kind, auth.user(), 60, 5.0)
}

// ------------------------------------------------------------ snippets

async fn store_text(st: &AppState, auth: &Authed, text: &str) -> ApiResult<BlobPut> {
    let cfg = st.read(&auth.org, |s| files_of(s)?.file_config()).await?;
    if text.len() as u64 > cfg.file_bytes {
        return Err(ApiError::new(ErrorCode::TooLarge, "The text is too large."));
    }
    let blobs = st.read(&auth.org, |s| files_of(s)?.blobs()).await?;
    let bytes = text.as_bytes().to_vec();
    let n = bytes.len() as u64;
    blobs
        .put(body_of(bytes), n, Some(n))
        .await
        .map_err(blob_err)
}

#[derive(Deserialize)]
pub struct NewSnippet {
    title: String,
    #[serde(default)]
    language: Option<String>,
    text: String,
}

pub async fn snippet_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body_(req): Body_<NewSnippet>,
) -> ApiResult<(StatusCode, Json<File>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    limit(&st, "snippet", &auth)?;
    crate::store::check_snippet(&req.title, req.language.as_deref(), &req.text)?;
    let put = store_text(&st, &auth, &req.text).await?;
    let u = auth.user().to_owned();
    let key = put.key.clone();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).create_snippet(&w, &u, &req.title, req.language.as_deref(), &req.text, &put)
        })
        .await;
    match r {
        Ok(c) => Ok((StatusCode::CREATED, Json(c.value))),
        Err(e) => {
            let _ = st
                .read(&auth.org, move |s| files_of(s)?.release_blob(&key))
                .await;
            Err(e.into())
        }
    }
}

#[derive(Deserialize)]
pub struct EditSnippet {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

pub async fn snippet_update(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    Body_(req): Body_<EditSnippet>,
) -> ApiResult<Json<File>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    limit(&st, "snippet", &auth)?;
    let put = match &req.text {
        Some(t) => Some(store_text(&st, &auth, t).await?),
        None => None,
    };
    let key = put.as_ref().map(|p| p.key.clone());
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).update_snippet(
                &w,
                &u,
                &f,
                req.title.as_deref(),
                req.language.as_deref(),
                req.text.as_deref(),
                put.as_ref(),
            )
        })
        .await;
    match r {
        Ok(c) => Ok(Json(c.value)),
        Err(e) => {
            if let Some(k) = key {
                let _ = st
                    .read(&auth.org, move |s| files_of(s)?.release_blob(&k))
                    .await;
            }
            Err(e.into())
        }
    }
}

#[derive(Deserialize)]
pub struct Transcript {
    transcript: String,
}

pub async fn transcript(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    Body_(req): Body_<Transcript>,
) -> ApiResult<Json<File>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    limit(&st, "snippet", &auth)?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).set_transcript(&w, &u, &f, &req.transcript)
        })
        .await?
        .value,
    ))
}

// ------------------------------------------------------------ public links

async fn link_body(st: &AppState, auth: &Authed, v: Value) -> ApiResult<Value> {
    let cfg = st.read(&auth.org, |s| files_of(s)?.file_config()).await?;
    // The URL is shown once, when the link is created (only a hash is kept).
    let mut body = json!({ "created": v["created"] });
    if let Some(t) = v["token"].as_str() {
        body["url"] = json!(format!(
            "{}/public/files/{}",
            cfg.public_url
                .trim_end_matches('/')
                .trim_end_matches("/v1/workspaces"),
            t
        ));
    }
    Ok(body)
}

pub async fn link_put(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    limit(&st, "plink", &auth)?;
    let u = auth.user().to_owned();
    let (v, new) = st
        .commit(&auth.org, move |s| sql(s).put_public_link(&w, &u, &f))
        .await?
        .value;
    let code = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((code, Json(link_body(&st, &auth, v).await?)))
}

pub async fn link_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| sql(s).get_public_link(&w, &u, &f))
        .await?;
    Ok(Json(link_body(&st, &auth, v).await?))
}

pub async fn link_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_public_link(&w, &u, &f))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn not_listed() -> ApiError {
    ApiError::not_found("path")
}

pub async fn public_file(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(token): P<String>,
    request: axum::extract::Request,
) -> ApiResult<Response> {
    let method = request.method().clone();
    let req = request.headers().clone();
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    let addr = st.config.client_addr(
        peer,
        req.get("x-forwarded-for").and_then(|h| h.to_str().ok()),
    );
    take(&st, &org.org_id, "public_file", &addr, 120, 10.0)?;
    let t = token.clone();
    let found: Option<(String, FileBlob)> = st.read(&org, move |s| sql(s).public_blob(&t)).await?;
    let Some((ws, blob)) = found else {
        return Err(ApiError::not_found("file"));
    };
    let blobs = st.read(&org, |s| files_of(s)?.blobs()).await?;
    let etag = quote_etag(&blob.sha256);
    let mut headers = HeaderMap::new();
    security(&mut headers);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=0, must-revalidate"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    if req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
    {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        *r.headers_mut() = headers;
        return Ok(r);
    }
    let served = if media::is_active_content(&blob.mime) {
        "application/octet-stream"
    } else {
        blob.mime.as_str()
    };
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(served).unwrap());
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition(&blob.name))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let total = blob.size;
    let range_h = req.get(header::RANGE).and_then(|v| v.to_str().ok());
    let (status, range) = match parse_range(range_h, total) {
        Rng::All => (StatusCode::OK, None),
        Rng::Part(a, b) => (StatusCode::PARTIAL_CONTENT, Some((a, b))),
        Rng::Bad => {
            headers.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
            );
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            *r.headers_mut() = headers;
            return Ok(r);
        }
    };
    let read = blobs.get(&blob.sha256, range).await;
    if method != Method::HEAD {
        let mut a = NewAction::new("file.downloaded", Actor::System, "file", &blob.id);
        a.workspace = Some(ws);
        a.ids.insert("via".into(), "public_link".into());
        a.source_ip = st.config.client_ip(
            peer,
            req.get("x-forwarded-for").and_then(|h| h.to_str().ok()),
        );
        if read.is_err() {
            a.outcome = Outcome::Failed;
        }
        st.reads
            .file(&org.org_id, a, status == StatusCode::PARTIAL_CONTENT);
    }
    let read = read.map_err(blob_err)?;
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(read.end - read.start),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {}-{}/{total}", read.start, read.end - 1))
                .unwrap(),
        );
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(read.body)
    };
    let mut r = Response::new(body);
    *r.status_mut() = status;
    *r.headers_mut() = headers;
    Ok(r)
}

// ------------------------------------------------------------ polls

#[derive(Deserialize)]
pub struct NewPollBody {
    question: String,
    options: Vec<String>,
    #[serde(default)]
    multiple: bool,
    #[serde(default)]
    anonymous: bool,
    #[serde(default)]
    closes_at: Option<u64>,
}

pub async fn poll_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body_(req): Body_<NewPollBody>,
) -> ApiResult<(StatusCode, Json<Message>)> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    st.policy_check(&auth.org.org_id, &w, auth.user(), &role, "post")?;
    limit(&st, "poll", &auth)?;
    // Hooks see each string of the poll as a post of its own. Too many
    // options are left to the store to refuse.
    let hctx = st.hook_ctx(&auth.org.org_id, &w, &c, auth.user());
    let (mut question, mut options) = (req.question, req.options);
    if st.has_hooks() && options.len() <= 10 {
        question = hook_poll_text(&st, &hctx, question).await?;
        for o in &mut options {
            *o = hook_poll_text(&st, &hctx, std::mem::take(o)).await?;
        }
    }
    let perms = policy::perms_for(&role);
    let u = auth.user().to_owned();
    let poll = NewPoll {
        question,
        options,
        multiple: req.multiple,
        anonymous: req.anonymous,
        closes_at: req.closes_at,
    };
    let m = st
        .commit(&auth.org, move |s| {
            sql(s).create_poll(&w, &u, &c, &poll, &perms)
        })
        .await?;
    st.hooks_after(hctx, MessageChange::Posted(m.value.clone()));
    Ok((StatusCode::CREATED, Json(m.value)))
}

/// The message hooks over one string of a poll. A poll holds plain text, so
/// a rewrite into rich content is refused.
async fn hook_poll_text(st: &AppState, ctx: &HookContext, text: String) -> ApiResult<String> {
    let post = st.hook_post(ctx, PostMessage::text(&text)).await?;
    match (post.content, post.text) {
        (None, Some(text)) => Ok(text),
        _ => Err(ApiError::field(
            "text",
            "A message rule changed this poll into something a poll cannot hold.",
        )),
    }
}

#[derive(Deserialize)]
pub struct VoteBody {
    options: Vec<String>,
}

pub async fn poll_vote(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    Body_(req): Body_<VoteBody>,
) -> ApiResult<Json<Message>> {
    vote(st, auth, w, c, ts, req.options).await
}

pub async fn poll_retract(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<Json<Message>> {
    vote(st, auth, w, c, ts, vec![]).await
}

async fn vote(
    st: Arc<AppState>,
    auth: Authed,
    w: String,
    c: String,
    ts: u64,
    options: Vec<String>,
) -> ApiResult<Json<Message>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    limit(&st, "vote", &auth)?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).vote_poll(&w, &u, &c, ts, &options)
        })
        .await?
        .value,
    ))
}

pub async fn poll_close(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<Json<Message>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).close_poll(&w, &u, &c, ts, admin_ok)
        })
        .await?
        .value,
    ))
}

// ------------------------------------------------------------ templates

#[derive(Deserialize, Default)]
pub struct TplQuery {
    kind: Option<String>,
}

pub async fn tpl_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<TplQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| {
            sql(s).list_templates(&w, &u, q.kind.as_deref())
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn tpl_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_template(&w, &u, &id))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct NewTpl {
    kind: String,
    name: String,
    spec: Value,
}

pub async fn tpl_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body_(req): Body_<NewTpl>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).create_template(&w, &u, &req.kind, &req.name, &req.spec, admin_ok)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v.value)))
}

#[derive(Deserialize)]
pub struct PatchTpl {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    spec: Option<Value>,
}

pub async fn tpl_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body_(req): Body_<PatchTpl>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).patch_template(
                &w,
                &u,
                &id,
                req.name.as_deref(),
                req.spec.as_ref(),
                admin_ok,
            )
        })
        .await?
        .value,
    ))
}

pub async fn tpl_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).delete_template(&w, &u, &id, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ bookmark folders

pub async fn folder_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_bookmark_folders(&w, &u, &c))
        .await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub struct NewFolder {
    name: String,
    #[serde(default)]
    position: Option<i64>,
}

pub async fn folder_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body_(req): Body_<NewFolder>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).create_bookmark_folder(&w, &u, &c, &req.name, req.position)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v.value)))
}

#[derive(Deserialize)]
pub struct PatchFolder {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    position: Option<i64>,
}

pub async fn folder_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, id)): P<(String, String, String)>,
    Body_(req): Body_<PatchFolder>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).patch_bookmark_folder(&w, &u, &c, &id, req.name.as_deref(), req.position)
        })
        .await?
        .value,
    ))
}

pub async fn folder_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, id)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_bookmark_folder(&w, &u, &c, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ call notes, analytics

pub async fn call_notes(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| sql(s).call_notes(&w, &u, &id))
            .await?
            .value,
    ))
}

#[derive(Deserialize)]
pub struct AnalyticsQuery {
    from: Option<String>,
    to: Option<String>,
    granularity: Option<String>,
}

pub async fn analytics(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<AnalyticsQuery>,
) -> ApiResult<Json<Value>> {
    super::admin::admin_scope(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let (from, to) = (
        q.from
            .ok_or_else(|| ApiError::field("from", "from is required."))?,
        q.to.ok_or_else(|| ApiError::field("to", "to is required."))?,
    );
    let g = q.granularity.unwrap_or_else(|| "day".into());
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).analytics(&w, &u, &from, &to, &g))
            .await?,
    ))
}
