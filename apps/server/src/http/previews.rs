//! Link-preview endpoints: the image proxy, removing a card, and the
//! workspace switch (protocol 8.7, 12).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{delete, get};
use parla_protocol::ErrorCode;
use serde::{Deserialize, Serialize};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body_, P, Q};
use crate::blob::BlobStore;
use crate::state::AppState;
use crate::store::sql;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/workspaces/{w}/previews/{sha}", get(image))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/images/{n}",
            get(block_image),
        )
        .route(
            "/v1/workspaces/{w}/forms/{handle}/images/{n}",
            get(form_image),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/previews",
            delete(remove),
        )
        .route(
            "/v1/workspaces/{w}/admin/link-previews",
            get(get_switch).put(put_switch),
        )
}

/// `GET /conversations/{c}/messages/{ts}/images/{n}`: the `n`th image by
/// address of a message, fetched when somebody asks (never when the message is
/// posted) through the preview fetcher and its limits, and sent on without
/// being stored. Only people who can read the message use it.
pub async fn block_image(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts, n)): P<(String, String, u64, usize)>,
) -> ApiResult<Response> {
    workspace_role(&st, &auth, &w).await?;
    super::commands::take(&st, &auth.org.org_id, "block_image", auth.user(), 20, 5.0)?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let m = st
        .read(&auth.org, move |s| s.get_message(&w2, &u, &c, ts))
        .await?;
    let blocks: Vec<serde_json::Value> = m
        .content
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| serde_json::to_value(b).ok())
        .collect();
    proxy_image(&st, blocks, n).await
}

/// `GET /forms/{handle}/images/{n}`: the same for the images of a modal view,
/// for the person the view was opened for.
pub async fn form_image(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle, n)): P<(String, String, usize)>,
) -> ApiResult<Response> {
    super::commands::take(&st, &auth.org.org_id, "block_image", auth.user(), 20, 5.0)?;
    let (u, w2) = (auth.user().to_owned(), w);
    let blocks = st
        .read(&auth.org, move |s| sql(s).view_blocks(&w2, &u, &handle))
        .await?;
    proxy_image(&st, blocks, n).await
}

async fn proxy_image(
    st: &Arc<AppState>,
    blocks: Vec<serde_json::Value>,
    n: usize,
) -> ApiResult<Response> {
    let not_found = || ApiError::not_found("image");
    let url = crate::store::app_blocks::image_urls(&blocks)
        .into_iter()
        .nth(n)
        .ok_or_else(not_found)?;
    let (bytes, mime) = st
        .previews
        .fetch_for_proxy(&url, st.clock.now_us())
        .await
        .ok_or_else(not_found)?;
    let mut r = Response::new(Body::from(bytes.as_ref().clone()));
    let h = r.headers_mut();
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    Ok(r)
}

pub async fn image(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, sha)): P<(String, String)>,
    req: HeaderMap,
) -> ApiResult<Response> {
    workspace_role(&st, &auth, &w).await?;
    let not_found = || ApiError::not_found("preview image");
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(not_found());
    }
    let s2 = sha.clone();
    let row = st
        .read(&auth.org, move |s| sql(s).preview_image(&s2))
        .await?
        .ok_or_else(not_found)?;
    let (w2, u2, s3) = (w.clone(), auth.user().to_owned(), sha.clone());
    if !st
        .read(&auth.org, move |s| {
            sql(s).preview_image_readable(&w2, &u2, &s3)
        })
        .await?
    {
        return Err(not_found());
    }
    let blobs = st.previews.images().ok_or_else(not_found)?;
    let etag = format!("\"{}\"", row.sha256);
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    headers.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    if req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag))
    {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        *r.headers_mut() = headers;
        return Ok(r);
    }
    let read = blobs
        .get(&row.sha256, None)
        .await
        .map_err(|_| not_found())?;
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&row.mime).unwrap(),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(read.end - read.start),
    );
    let mut r = Response::new(Body::from_stream(read.body));
    *r.headers_mut() = headers;
    Ok(r)
}

#[derive(Deserialize, Default)]
pub struct RemoveParams {
    url: Option<String>,
}

/// `DELETE .../messages/{ts}/previews[?url=]`: the author or an admin removes
/// one card (by its link) or all of them.
pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    Q(q): Q<RemoveParams>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    let admin = matches!(role.as_str(), "owner" | "admin");
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).preview_hide(&w, &u, admin, &c, ts, q.url.as_deref())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize)]
pub struct Switch {
    pub enabled: bool,
}

pub async fn get_switch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<axum::Json<Switch>> {
    let role = workspace_role(&st, &auth, &w).await?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::new(ErrorCode::Forbidden, "Admins only."));
    }
    let on = st
        .read(&auth.org, move |s| sql(s).previews_enabled(&w))
        .await?;
    Ok(axum::Json(Switch {
        enabled: on && st.previews.enabled(),
    }))
}

pub async fn put_switch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body_(req): Body_<Switch>,
) -> ApiResult<axum::Json<Switch>> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::new(ErrorCode::Forbidden, "Admins only."));
    }
    let on = req.enabled;
    st.read(&auth.org, move |s| sql(s).set_previews_enabled(&w, on))
        .await?;
    Ok(axum::Json(Switch {
        enabled: on && st.previews.enabled(),
    }))
}
