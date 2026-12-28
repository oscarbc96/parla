//! Permalinks and their public pages: `/v1/permalinks/{uuid}`,
//! `/m/{uuid}` and the unsubscribe link of notification emails.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use protocol::{PermalinkTarget, encode_component};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Org, OrgOnly, P};
use crate::lang::{Lang, text};
use crate::state::AppState;
use crate::store::sql;

fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub async fn permalink(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(uuid): P<String>,
) -> ApiResult<Json<PermalinkTarget>> {
    if !id_ok(&uuid) {
        return Err(ApiError::not_found("message"));
    }
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).permalink_target(&u, &uuid))
            .await?,
    ))
}

/// `GET /m/{uuid}`: needs no sign-in and says nothing about the message; it
/// hands the link to the app.
pub async fn open(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(uuid): P<String>,
) -> ApiResult<Response> {
    hand_over(&st, &org.org_id, "m", &uuid)
}

/// `GET /d/{uuid}`: the same for a document.
pub async fn open_document(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(uuid): P<String>,
) -> ApiResult<Response> {
    hand_over(&st, &org.org_id, "d", &uuid)
}

/// `GET /l/{uuid}`: the same for a list.
pub async fn open_list(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(uuid): P<String>,
) -> ApiResult<Response> {
    hand_over(&st, &org.org_id, "l", &uuid)
}

fn hand_over(st: &AppState, org: &str, kind: &str, uuid: &str) -> ApiResult<Response> {
    if !id_ok(uuid) {
        return Err(ApiError::not_found("page"));
    }
    let to = format!(
        "parla://{kind}/{uuid}?origin={}",
        encode_component(&st.public_url(org))
    );
    let mut r = StatusCode::FOUND.into_response();
    r.headers_mut().insert(
        header::LOCATION,
        HeaderValue::from_str(&to).map_err(|_| ApiError::not_found("page"))?,
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

/// A page of the mail link, in the language of the request.
fn page(l: Lang, org: Option<&str>, title: &str, lead: &str, body: &str) -> Response {
    let html = super::pages_ui::shell(l, title, org, false, lead, body);
    // The address carries a token: keep these pages out of search indexes.
    let html = html.replacen(
        "<head>",
        "<head><meta name=\"robots\" content=\"noindex\">",
        1,
    );
    let mut r = Html(html).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_LANGUAGE, HeaderValue::from_static(l.code()));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(super::pages_ui::csp()),
    );
    r
}

fn esc(s: &str) -> String {
    super::pages_ui::esc(s)
}

/// A mail link that does not work: the status of `e` on a page, not as JSON.
async fn failed(st: &AppState, org: &Org, headers: &HeaderMap, e: ApiError) -> Response {
    let l = crate::lang::for_request(st, org, headers).await;
    let name = super::org_name(st, org).await;
    let status = e.into_response().status();
    let (title, what) = if status == StatusCode::NOT_FOUND {
        ("p.unsub.bad.title", "p.unsub.bad.text")
    } else {
        ("p.unsub.failed.title", "p.unsub.failed.text")
    };
    let mut r = page(
        l,
        name.as_deref(),
        text(l, title),
        &super::pages_ui::tile(super::pages_ui::BAD_LINK),
        &format!("<p class=\"muted\">{}</p>", esc(text(l, what))),
    );
    *r.status_mut() = status;
    r
}

/// A link in an email is fetched by mail scanners: `GET` only shows a button.
pub async fn unsubscribe_page(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: HeaderMap,
    P(token): P<String>,
) -> Response {
    if !id_ok(&token) {
        return failed(&st, &org, &headers, ApiError::not_found("page")).await;
    }
    let l = crate::lang::for_request(&st, &org, &headers).await;
    let name = super::org_name(&st, &org).await;
    page(
        l,
        name.as_deref(),
        text(l, "p.unsub.ask"),
        &super::pages_ui::tile(super::pages_ui::MUTE),
        &format!(
            "<form method=\"post\"><button type=\"submit\">{}</button></form>",
            esc(text(l, "p.unsub.button"))
        ),
    )
}

pub async fn unsubscribe(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: HeaderMap,
    P(token): P<String>,
) -> Response {
    if !id_ok(&token) {
        return failed(&st, &org, &headers, ApiError::not_found("subscription")).await;
    }
    if let Err(e) = st
        .commit(&org, move |s| sql(s).unsubscribe_email(&token))
        .await
    {
        return failed(&st, &org, &headers, e.into()).await;
    }
    let l = crate::lang::for_request(&st, &org, &headers).await;
    let name = super::org_name(&st, &org).await;
    page(
        l,
        name.as_deref(),
        text(l, "p.unsub.done.title"),
        &super::pages_ui::tile(super::pages_ui::OK),
        &format!(
            "<p class=\"muted\">{}</p>",
            esc(text(l, "p.unsub.done.text"))
        ),
    )
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/permalinks/{uuid}", get(permalink))
        .route("/m/{uuid}", get(open))
        .route("/d/{uuid}", get(open_document))
        .route("/l/{uuid}", get(open_list))
        .route(
            "/v1/unsubscribe/{token}",
            get(unsubscribe_page).post(unsubscribe),
        )
}
