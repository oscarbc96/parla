//! Lists (protocol 9.40.5).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, put};
use parla_server_ext::{Actor, NewAction};
use protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::commands::take;
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q, SourceIp};
use crate::state::AppState;
use crate::store::{CSV_SYNC_BYTES, ColsSaved, RowSaved, csv_parse, sql};

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/lists", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/lists/{id}",
            get(get_one).patch(rename).delete(remove),
        )
        .route("/v1/workspaces/{w}/lists/{id}/columns", put(columns))
        .route(
            "/v1/workspaces/{w}/lists/{id}/rows",
            get(rows).post(row_create),
        )
        .route("/v1/workspaces/{w}/lists/{id}/rows.csv", get(rows_csv))
        .route("/v1/workspaces/{w}/list-imports/{id}", get(import_state))
        .route(
            "/v1/workspaces/{w}/lists/{id}/rows/{row}",
            axum::routing::patch(row_patch).delete(row_delete),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/rows/{row}/follow",
            put(follow).delete(unfollow),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/rows/{row}/comments",
            get(comments).post(comment_add),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/rows/{row}/comments/{cid}",
            axum::routing::patch(comment_patch).delete(comment_delete),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/views/{view}",
            put(view_put).delete(view_delete),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/views/{view}/order",
            get(order_get).put(order_put),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/shares",
            get(shares).post(share),
        )
        .route(
            "/v1/workspaces/{w}/lists/{id}/shares/{share}",
            axum::routing::delete(unshare),
        )
        .route("/v1/workspaces/{w}/search/lists", get(search))
}

fn conflict(what: &str, revision: u64) -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        format!("The {what} changed since you read it. Fetch it and try again."),
    )
    .with_detail(json!({ "revision": revision }))
}

async fn writer(st: &AppState, auth: &Authed, w: &str) -> ApiResult<()> {
    auth.require_write()?;
    workspace_role(st, auth, w).await?;
    take(st, &auth.org.org_id, "listwrite", auth.user(), 100, 20.0)
}

#[derive(Deserialize)]
pub struct NewList {
    title: String,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    columns: Option<Value>,
    /// An uploaded CSV file to make the list from.
    #[serde(default)]
    from_file: Option<String>,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewList>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    if let Some(file) = req.from_file.clone() {
        return import_csv(&st, &auth, w, u, file, req).await;
    }
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).create_list(
                &w,
                &u,
                &req.title,
                req.conversation.as_deref(),
                req.columns.as_ref(),
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v.value)))
}

/// `POST /lists` with `from_file`: a small CSV file makes the list at once
/// (`201`); a large one is queued as a job (`202`, see `GET /list-imports/{id}`).
async fn import_csv(
    st: &Arc<AppState>,
    auth: &Authed,
    w: String,
    u: String,
    file: String,
    req: NewList,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (w2, u2, f2) = (w.clone(), u.clone(), file.clone());
    let (sha, size) = st
        .read(&auth.org, move |s| sql(s).list_csv_source(&w2, &u2, &f2))
        .await?;
    if size > CSV_SYNC_BYTES {
        let v = st
            .commit(&auth.org, move |s| {
                sql(s).queue_list_import(
                    &w,
                    &u,
                    &req.title,
                    req.conversation.as_deref(),
                    &file,
                    req.columns.as_ref(),
                )
            })
            .await?;
        return Ok((StatusCode::ACCEPTED, Json(v.value)));
    }
    let bytes = crate::list_import::read_file(&auth.org, &sha).await?;
    let table = csv_parse(&bytes)?;
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).import_list_csv(
                &w,
                &u,
                &req.title,
                req.conversation.as_deref(),
                &table,
                req.columns.as_ref(),
                None,
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v.value)))
}

pub async fn import_state(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).list_import_state(&w, &u, &id))
            .await?,
    ))
}

/// `GET /lists/{id}/rows.csv`: the rows the reader may see, written a chunk
/// at a time.
pub async fn rows_csv(
    State(st): State<Arc<AppState>>,
    method: axum::http::Method,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    SourceIp(ip): SourceIp,
) -> ApiResult<axum::response::Response> {
    use axum::body::{Body as AxBody, Bytes};
    use axum::http::{HeaderValue, header};
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let mut a = NewAction::new("list.csv_downloaded", Actor::User(u.clone()), "list", &id);
    a.workspace = Some(w.clone());
    a.source_ip = ip;
    let fetch = {
        let (st, org, w, u, id) = (st.clone(), auth.org.clone(), w, u, id);
        move |offset: i64| {
            let (st, org, w, u, id) = (st.clone(), org.clone(), w.clone(), u.clone(), id.clone());
            async move {
                st.read(&org, move |s| sql(s).export_list_csv(&w, &u, &id, offset))
                    .await
            }
        }
    };
    // The first chunk is read before the answer starts, so a refusal is an
    // ordinary error response.
    let first = fetch(0).await?;
    // axum answers HEAD with the GET route; nothing is sent then.
    if method != axum::http::Method::HEAD {
        st.reads.csv(&auth.org.org_id, a);
    }
    let name = first.name.clone();
    let stream = futures_util::stream::unfold((Some(first), fetch), |(chunk, fetch)| async move {
        let chunk = chunk?;
        let next = match chunk.next {
            Some(offset) => match fetch(offset).await {
                Ok(c) => Some(c),
                Err(e) => {
                    return Some((Err(std::io::Error::other(e.to_string())), (None, fetch)));
                }
            },
            None => None,
        };
        Some((
            Ok::<Bytes, std::io::Error>(Bytes::from(chunk.text)),
            (next, fetch),
        ))
    });
    let mut r = axum::response::Response::new(AxBody::from_stream(stream));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(r)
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
            sql(s).list_lists(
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

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_list(&w, &u, &id))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct Title {
    title: String,
}

pub async fn rename(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Title>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).rename_list(&w, &u, &id, &req.title)
        })
        .await?
        .value,
    ))
}

pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).delete_list(&w, &u, &id, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Columns {
    revision: u64,
    columns: Value,
}

pub async fn columns(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Columns>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_list_columns(&w, &u, &id, req.revision, &req.columns)
        })
        .await?
        .value;
    match r {
        ColsSaved::List(v) => Ok(Json(v)),
        ColsSaved::Conflict(rev) => Err(conflict("list", rev)),
    }
}

#[derive(Deserialize)]
pub struct Cells {
    cells: Value,
}

pub async fn row_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Cells>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).create_list_row(&w, &u, &id, &req.cells)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v.value)))
}

#[derive(Deserialize)]
pub struct RowPatch {
    revision: u64,
    cells: Value,
}

pub async fn row_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
    Body(req): Body<RowPatch>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_list_row(&w, &u, &id, &row, req.revision, &req.cells)
        })
        .await?
        .value;
    match r {
        RowSaved::Row(v) => Ok(Json(v)),
        RowSaved::Conflict(rev) => Err(conflict("row", rev)),
    }
}

pub async fn row_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_list_row(&w, &u, &id, &row)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct RowsQuery {
    sort: Option<String>,
    dir: Option<String>,
    filter: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn rows(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<RowsQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_list_rows(
                &w,
                &u,
                &id,
                q.sort.as_deref(),
                q.dir.as_deref(),
                q.filter.as_deref(),
                q.cursor.as_deref(),
                q.limit,
            )
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

pub async fn view_put(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, view)): P<(String, String, String)>,
    Body(spec): Body<Value>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).put_list_view(&w, &u, &id, &view, &spec)
        })
        .await?
        .value,
    ))
}

pub async fn order_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, view)): P<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).get_list_view_order(&w, &u, &id, &view)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
pub struct OrderBody {
    #[serde(default)]
    group: Option<String>,
    rows: Vec<String>,
}

pub async fn order_put(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, view)): P<(String, String, String)>,
    Body(req): Body<OrderBody>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.commit(&auth.org, move |s| {
            sql(s).put_list_view_order(&w, &u, &id, &view, req.group.as_deref(), &req.rows)
        })
        .await?
        .value,
    ))
}

pub async fn view_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, view)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_list_view(&w, &u, &id, &view)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn shares(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let items = st
        .read(&auth.org, move |s| {
            sql(s).list_list_shares(&w, &u, &id, admin_ok)
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub struct ShareBody {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    conversation: Option<String>,
    permission: String,
}

pub async fn share(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<ShareBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let (v, new) = st
        .commit(&auth.org, move |s| {
            sql(s).share_list(
                &w,
                &u,
                &id,
                req.user.as_deref(),
                req.conversation.as_deref(),
                &req.permission,
                admin_ok,
            )
        })
        .await?
        .value;
    Ok((
        if new {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(v),
    ))
}

pub async fn unshare(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, sid)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).unshare_list(&w, &u, &id, &sid, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct SearchQ {
    q: Option<String>,
    limit: Option<u32>,
}

pub async fn search(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<SearchQ>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| {
            sql(s).search_lists(&w, &u, q.q.as_deref().unwrap_or(""), q.limit)
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

// ---------------------------------------------------------------- comments

#[derive(Deserialize, Default)]
pub struct CommentQuery {
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn comments(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
    Q(q): Q<CommentQuery>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_row_comments(&w, &u, &id, &row, q.cursor.as_deref(), q.limit)
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

#[derive(Deserialize)]
pub struct CommentText {
    text: String,
}

#[derive(Deserialize)]
pub struct NewComment {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    content: Option<Value>,
}

/// Following has its own, wider bucket: one call per row, up to 500 rows.
async fn follower(st: &AppState, auth: &Authed, w: &str) -> ApiResult<()> {
    auth.require_write()?;
    workspace_role(st, auth, w).await?;
    take(st, &auth.org.org_id, "listfollow", auth.user(), 600, 100.0)
}

pub async fn follow(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    follower(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).follow_list_row(&w, &u, &id, &row)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unfollow(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    follower(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).unfollow_list_row(&w, &u, &id, &row)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn comment_add(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row)): P<(String, String, String)>,
    Body(req): Body<NewComment>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).add_list_row_comment(
                &w,
                &u,
                &id,
                &row,
                req.text.as_deref(),
                req.content.as_ref(),
            )
        })
        .await?
        .value;
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn comment_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row, cid)): P<(String, String, String, String)>,
    Body(req): Body<CommentText>,
) -> ApiResult<Json<Value>> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .commit(&auth.org, move |s| {
            sql(s).update_list_row_comment(&w, &u, &id, &row, &cid, &req.text)
        })
        .await?
        .value;
    Ok(Json(v))
}

pub async fn comment_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, row, cid)): P<(String, String, String, String)>,
) -> ApiResult<StatusCode> {
    writer(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).delete_list_row_comment(&w, &u, &id, &row, &cid, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
