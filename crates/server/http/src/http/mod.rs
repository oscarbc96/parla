//! The HTTP router (spec 5.1). `router(state)` has the routes at the root;
//! `lib::app` mounts it under the public URL's path prefix.

mod access_logs;
mod activity;
mod admin;
mod admin_convs;
mod app_grants;
mod apps;
mod auth;
mod bots;
mod call_guests;
mod calls;
mod commands;
pub(crate) use commands::deliver_org as deliver_to_bot;
mod content_extras;
mod conversations;
mod creds;
mod discovery;
mod documents;
mod drafts;
mod email_posting;
mod error;
mod events;
mod exports;
pub(crate) mod extract;
mod files;
mod flows;
mod integration_requests;
mod invite_requests;
mod kept;
mod limits;
mod lists;
mod message_seen;
mod messages;
mod pages;
pub(crate) use pages::ClientAddr;
#[doc(hidden)]
pub use pages::url_path as cookie_path_of;
pub(crate) use ws_buffers::small_buffers;
mod opener;
pub(crate) mod pages_ui;
mod passkeys;
mod people;
mod previews;
mod push;
mod reactions;
mod read_state;
pub(crate) mod recheck;
pub(crate) mod redirect_sign_in;
pub(crate) mod refused;
mod scheduled;
mod search;
mod share;
mod subs;
mod threads;
// Public for the tests only.
#[doc(hidden)]
pub mod webinars;
mod ws_buffers;

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::http::{Method, StatusCode, Uri};
use axum::routing::{delete, get, post, put};
use protocol::{ErrorBody, ErrorCode};

pub use error::{ApiError, ApiResult};
pub use extract::{Authed, resolve_org};

use crate::state::AppState;

pub fn router(state: Arc<AppState>) -> Router {
    use crate::seams::Part;
    let parts = state.seams.parts;
    let mut r = Router::new();
    if parts.contains(Part::Api) {
        r = r.merge(api_routes(&state));
    }
    if parts.contains(Part::Events) {
        r = r.route("/v1/workspaces/{w}/events", get(events::events));
    }
    if parts.contains(Part::Media) && state.features.relay().is_some() {
        r = r.route("/v1/media/{call}", get(crate::media::ws::media));
    }
    if parts.contains(Part::Identity) {
        r = r
            .merge(auth::identity_routes(&state))
            .merge(account_pages(&state, pages::routes()))
            .merge(passkeys::routes())
            .merge(account_pages(&state, passkeys::web_routes()))
            .merge(account_pages(&state, passkeys::page_routes()));
    }
    if parts.contains(Part::Ops) {
        r = r.merge(crate::ops::http::routes());
    }
    r.method_not_allowed_fallback(method_not_allowed)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            limits::limit,
        ))
        .with_state(state)
}

/// The account pages and their calls: the opener and origin checks of
/// [`opener`], inside the page language and under the organisation's name.
fn account_pages(state: &Arc<AppState>, r: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    r.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        opener::layer,
    ))
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        crate::lang::layer,
    ))
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        org_header,
    ))
}

/// Puts the organisation's name above the card of every page of the request.
async fn org_header(
    axum::extract::State(st): axum::extract::State<Arc<AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (parts, body) = req.into_parts();
    let name = match resolve_org(&st, &parts) {
        Ok(org) => org_name(&st, &org).await,
        Err(_) => None,
    };
    let req = axum::extract::Request::from_parts(parts, body);
    match name {
        Some(n) => pages_ui::with_org(n, next.run(req)).await,
        None => next.run(req).await,
    }
}

/// The organisation's name, for the header of a page.
pub(crate) async fn org_name(
    st: &AppState,
    org: &parla_server_ext::OrgContext<dyn crate::store::Storage>,
) -> Option<String> {
    st.read(org, |s| s.get_org()).await.ok().map(|o| o.name)
}

/// The `api` group: every route of the protocol except the event socket.
fn api_routes(state: &Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .merge(call_guests::routes())
        .merge(crate::guest_page::routes())
        .merge(crate::web_client::routes())
        .route("/.well-known/parla", get(discovery::discovery))
        .route("/v1/session", get(discovery::session))
        .route("/v1/workspaces/{w}/bootstrap", get(discovery::bootstrap))
        .merge(refused::recorded(
            state,
            Router::new().route(
                "/v1/workspaces/{w}/conversations",
                get(conversations::list).post(conversations::create),
            ),
        ))
        .route(
            "/v1/workspaces/{w}/conversations/direct",
            post(conversations::direct),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/join",
            post(conversations::join),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/leave",
            post(conversations::leave),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/members",
            get(conversations::members).post(conversations::invite),
        )
        .merge(refused::recorded(
            state,
            Router::new().route(
                "/v1/workspaces/{w}/conversations/{c}/members/{u}",
                delete(conversations::remove_member).patch(admin_convs::patch_member_role),
            ),
        ))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages",
            get(messages::history).post(messages::post),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}",
            get(messages::get)
                .patch(messages::edit)
                .delete(messages::delete),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/read",
            post(messages::mark_read),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/typing",
            post(messages::typing),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/threads/{root}",
            get(messages::thread),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/threads/{root}/follow",
            put(threads::follow).delete(threads::unfollow),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/threads/{root}/read",
            post(threads::mark_read),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/reactions/{emoji}",
            get(reactions::list)
                .put(reactions::add)
                .delete(reactions::remove),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/prefs",
            put(read_state::set_prefs),
        )
        .route("/v1/workspaces/{w}/files", post(files::create))
        .route("/v1/workspaces/{w}/storage", get(files::storage))
        .route(
            "/v1/workspaces/{w}/files/{f}",
            get(files::get).patch(files::patch).delete(files::delete),
        )
        .route(
            "/v1/workspaces/{w}/files/{f}/upload/{token}",
            put(files::upload),
        )
        .route(
            "/v1/workspaces/{w}/files/{f}/complete",
            post(files::complete),
        )
        .route("/v1/workspaces/{w}/files/{f}/content", get(files::content))
        .route(
            "/v1/workspaces/{w}/files/{f}/preview",
            get(files::get_preview).put(files::put_preview),
        )
        .route("/v1/workspaces/{w}/search/messages", get(search::messages))
        .route("/v1/workspaces/{w}/search/files", get(search::files))
        .route(
            "/v1/workspaces/{w}/search/conversations",
            get(search::conversations),
        )
        .route("/v1/workspaces/{w}/threads", get(threads::inbox))
        .route("/v1/workspaces/{w}/counts", get(read_state::counts))
        .merge(people::routes())
        .merge(refused::recorded(state, bots::routes()))
        .merge(refused::recorded(state, commands::routes()))
        .merge(refused::recorded(state, subs::routes()))
        .merge(apps::routes())
        .merge(refused::recorded(state, flows::routes()))
        .merge(documents::routes())
        .merge(previews::routes())
        .merge(kept::routes())
        .merge(calls::routes())
        .merge(webinars::routes())
        .merge(content_extras::routes())
        .merge(lists::routes())
        .merge(drafts::routes())
        .merge(share::routes())
        .merge(scheduled::routes())
        .merge(refused::recorded(state, auth::account_routes()))
        .merge(refused::recorded(state, admin_convs::routes()))
        .merge(activity::routes())
        .merge(refused::recorded(state, invite_requests::routes()))
        .merge(refused::recorded(state, integration_requests::routes()))
        .merge(message_seen::routes())
        .merge(push::routes())
        .merge(refused::recorded(state, admin::routes()))
        .merge(exports::routes())
        .merge(refused::recorded(state, creds::routes()))
        .merge(email_posting::routes())
        .merge(access_logs::routes())
        .merge(refused::recorded(state, app_grants::routes()))
        .merge(crate::seams::ext_routes(state))
}

async fn method_not_allowed() -> ApiError {
    ApiError::invalid("Method not allowed for this path.").status(StatusCode::METHOD_NOT_ALLOWED)
}

/// Protocol path families this server does not implement, none today: every
/// family the protocol names has routes, so an unknown path under one is a 404.
const UNSUPPORTED_WS: &[&str] = &[];
const UNSUPPORTED_V1: &[&str] = &[];
const UNSUPPORTED_CONV: &[&str] = &[];

/// Unknown paths: `422 unsupported` for protocol paths this server does not
/// implement, `404 not_found` for anything else.
pub async fn fallback(method: Method, uri: Uri) -> (StatusCode, Json<ErrorBody>) {
    let _ = method;
    let path = uri.path();
    let rest = path.find("/v1/").map(|i| &path[i + 4..]).unwrap_or("");
    let seg: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    let unsupported = match seg.as_slice() {
        [first, ..] if UNSUPPORTED_V1.contains(first) => true,
        ["workspaces", _, s, ..] if UNSUPPORTED_WS.contains(s) => true,
        ["workspaces", _, "conversations", _] => true,
        ["workspaces", _, "conversations", _, s, ..] if UNSUPPORTED_CONV.contains(s) => true,
        _ => false,
    };
    let (status, code, msg) = if unsupported {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::Unsupported,
            "This server does not support that call.",
        )
    } else {
        (StatusCode::NOT_FOUND, ErrorCode::NotFound, "No such path.")
    };
    (status, Json(ErrorBody::new(code, msg)))
}
