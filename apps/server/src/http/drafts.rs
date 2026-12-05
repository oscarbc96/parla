//! Drafts, stars, sections and personal preferences (protocol 9.6 to 9.8).
//! All of it is per user; events reach that user only.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch, put};
use parla_protocol::{
    CreateSection, Draft, EmailPrefs, ErrorCode, Keywords, Page, PatchSection, PutDraft, Section,
    SectionOrder, SidebarPrefs,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q, RawJson};
use crate::state::AppState;
use crate::store::{DraftOutcome, sql};

#[derive(Deserialize, Default)]
pub struct RootQuery {
    thread_root: Option<u64>,
}

#[derive(Deserialize, Default)]
pub struct PageParams {
    limit: Option<u32>,
    cursor: Option<String>,
}

/// Longest connection id and the characters it may hold.
pub fn valid_connection(c: &str) -> bool {
    !c.is_empty()
        && c.len() <= 64
        && c.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

/// The `X-Parla-Connection` header: the socket whose client makes this
/// request. Absent or malformed is `None` (everyone gets every event).
pub struct Origin(pub Option<String>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Origin {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .headers
                .get("x-parla-connection")
                .and_then(|v| v.to_str().ok())
                .filter(|v| valid_connection(v))
                .map(str::to_owned),
        ))
    }
}

pub async fn put_draft(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Origin(origin): Origin,
    P((w, c)): P<(String, String)>,
    Body(req): Body<PutDraft>,
) -> ApiResult<Json<Draft>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit_from(&auth.org, origin, move |s| {
            sql(s).put_draft(&w, &u, &c, req)
        })
        .await?;
    match r.value {
        DraftOutcome::Saved(d) => Ok(Json(d)),
        DraftOutcome::Conflict(current) => Err(ApiError::new(
            ErrorCode::Conflict,
            "The draft changed elsewhere. Merge and send again with its revision.",
        )
        .with_detail(json!({ "draft": current }))),
    }
}

pub async fn get_draft(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Q(q): Q<RootQuery>,
) -> ApiResult<Json<Draft>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).get_draft(&w, &u, &c, q.thread_root)
        })
        .await?,
    ))
}

pub async fn delete_draft(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Origin(origin): Origin,
    P((w, c)): P<(String, String)>,
    Q(q): Q<RootQuery>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit_from(&auth.org, origin, move |s| {
        sql(s).delete_draft(&w, &u, &c, q.thread_root)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_drafts(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<PageParams>,
) -> ApiResult<Json<Page<Draft>>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).list_drafts(&w, &u, q.cursor.as_deref(), q.limit)
        })
        .await?,
    ))
}

pub async fn star(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).star_conversation(&w, &u, &c))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unstar(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).unstar_conversation(&w, &u, &c))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn sections(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Page<Section>>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_sections(&w, &u))
        .await?;
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

pub async fn section_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateSection>,
) -> ApiResult<(StatusCode, Json<Section>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).create_section(&w, &u, req))
        .await?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn section_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchSection>,
) -> ApiResult<Json<Section>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).patch_section(&w, &u, &id, req))
        .await?;
    Ok(Json(r.value))
}

pub async fn section_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_section(&w, &u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn section_order(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<SectionOrder>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).order_sections(&w, &u, &req.ids))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn sidebar_prefs(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    RawJson(body): RawJson,
) -> ApiResult<Json<SidebarPrefs>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    if !body.is_object() {
        return Err(ApiError::invalid("The body must be a JSON object."));
    }
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).put_sidebar_prefs(&w, &u, &body))
        .await?;
    Ok(Json(r.value))
}

pub async fn keywords(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<Keywords>,
) -> ApiResult<Json<Keywords>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_keywords(&w, &u, &req.keywords)
        })
        .await?;
    Ok(Json(Keywords { keywords: r.value }))
}

#[derive(Deserialize)]
pub struct EmailBody {
    mode: String,
    delay_s: Option<u64>,
}

pub async fn email_prefs(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<EmailBody>,
) -> ApiResult<Json<EmailPrefs>> {
    if !st.auth.mailer().enabled() {
        return Err(ApiError::unsupported());
    }
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_email_prefs(&w, &u, &req.mode, req.delay_s)
        })
        .await?;
    Ok(Json(r.value))
}

/// The extra keys of bootstrap `prefs`.
pub async fn bootstrap_extra(
    st: &AppState,
    auth: &Authed,
    ws: &str,
) -> ApiResult<std::collections::BTreeMap<String, Value>> {
    let (w, u) = (ws.to_owned(), auth.user().to_owned());
    Ok(st
        .read(&auth.org, move |s| sql(s).bootstrap_prefs(&w, &u))
        .await?)
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/v1/workspaces/{w}/conversations/{c}/draft",
            put(put_draft).get(get_draft).delete(delete_draft),
        )
        .route("/v1/workspaces/{w}/drafts", get(list_drafts))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/star",
            put(star).delete(unstar),
        )
        .route(
            "/v1/workspaces/{w}/sections",
            get(sections).post(section_create),
        )
        .route("/v1/workspaces/{w}/sections/order", put(section_order))
        .route(
            "/v1/workspaces/{w}/sections/{id}",
            patch(section_patch).delete(section_delete),
        )
        .route("/v1/workspaces/{w}/prefs/sidebar", put(sidebar_prefs))
        .route("/v1/workspaces/{w}/prefs/keywords", put(keywords))
        .route("/v1/workspaces/{w}/prefs/email", put(email_prefs))
}
