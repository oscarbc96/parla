//! Lists the user keeps (protocol 9.4): pins, bookmarks, saved for later and
//! custom emoji.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use protocol::{
    Bookmark, CreateBookmark, CreateEmoji, Emoji, ErrorCode, Page, PatchBookmark, Pin, PutSaved,
    SavedItem,
};
use serde::Deserialize;

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, P, Q};
use crate::state::AppState;
use crate::store::sql;

#[derive(Deserialize, Default)]
pub struct PageParams {
    limit: Option<u32>,
    cursor: Option<String>,
    state: Option<String>,
}

/// `can.pin`: the policy that lets someone pin and unpin.
async fn require_pin(st: &AppState, auth: &Authed, w: &str) -> ApiResult<()> {
    let admin = auth.has_scope("admin");
    workspace_role(st, auth, w).await?;
    let (ws, u) = (w.to_owned(), auth.user().to_owned());
    let p = st
        .read(&auth.org, move |s| sql(s).policies_of(&ws, &u, admin))
        .await?;
    if p.can("pin") {
        Ok(())
    } else {
        Err(
            ApiError::new(ErrorCode::Forbidden, "Your role may not pin messages.")
                .with_policy("pin"),
        )
    }
}

pub async fn pins(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Q(q): Q<PageParams>,
) -> ApiResult<Json<Page<Pin>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).list_pins(&w, &u, &c, q.cursor.as_deref(), q.limit)
        })
        .await?,
    ))
}

pub async fn pin(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    require_pin(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).pin_message(&w, &u, &c, ts))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unpin(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    require_pin(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).unpin_message(&w, &u, &c, ts))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn bookmarks(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<Json<Page<Bookmark>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).list_bookmarks(&w, &u, &c))
            .await?,
    ))
}

pub async fn bookmark_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<CreateBookmark>,
) -> ApiResult<(StatusCode, Json<Bookmark>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).create_bookmark(&w, &u, &c, req))
        .await?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn bookmark_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, id)): P<(String, String, String)>,
    Body(req): Body<PatchBookmark>,
) -> ApiResult<Json<Bookmark>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_bookmark(&w, &u, &c, &id, req)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn bookmark_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, id)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_bookmark(&w, &u, &c, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn saved(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<PageParams>,
) -> ApiResult<Json<Page<SavedItem>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).list_saved(&w, &u, q.state.as_deref(), q.cursor.as_deref(), q.limit)
        })
        .await?,
    ))
}

pub async fn saved_put(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    OptJson(body): OptJson<PutSaved>,
) -> ApiResult<Json<SavedItem>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).put_saved(&w, &u, &c, ts, body))
        .await?;
    Ok(Json(r.value))
}

pub async fn saved_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_saved(&w, &u, &c, ts))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn emoji_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<PageParams>,
) -> ApiResult<Json<Page<Emoji>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).list_emoji(&w, &u, q.cursor.as_deref(), q.limit)
        })
        .await?,
    ))
}

pub async fn emoji_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateEmoji>,
) -> ApiResult<(StatusCode, Json<Emoji>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).create_emoji(&w, &u, req))
        .await?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn emoji_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, name)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).delete_emoji_scoped(&w, &u, &name, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{get, patch, put};
    axum::Router::new()
        .route("/v1/workspaces/{w}/conversations/{c}/pins", get(pins))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/pins/{ts}",
            put(pin).delete(unpin),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/bookmarks",
            get(bookmarks).post(bookmark_create),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/bookmarks/{id}",
            patch(bookmark_patch).delete(bookmark_delete),
        )
        .route("/v1/workspaces/{w}/saved", get(saved))
        .route(
            "/v1/workspaces/{w}/saved/{c}/{ts}",
            put(saved_put).delete(saved_delete),
        )
        .route(
            "/v1/workspaces/{w}/emoji",
            get(emoji_list).post(emoji_create),
        )
        .route(
            "/v1/workspaces/{w}/emoji/{name}",
            axum::routing::delete(emoji_delete),
        )
}
