//! Health, readiness and metrics endpoints, and the request middleware (id,
//! log line, metrics).

use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use super::Level;
use super::metrics::Gauges;
use crate::auth::tokens::{ct_eq_str, random_token};
use crate::state::AppState;
use crate::store::{latest_version, sql};

/// `/healthz`, `/readyz` and `/metrics` on the main listener.
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_main))
}

/// The router of the separate metrics listener (`metrics.listen`).
pub fn metrics_app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_separate))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            request_layer,
        ))
        .with_state(state)
}

pub async fn healthz() -> Response {
    plain(StatusCode::OK, "{\"status\":\"ok\"}")
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Ready when the process is not draining, the database answers and its
/// schema is at this binary's level.
pub async fn readyz(State(st): State<Arc<AppState>>) -> Response {
    if st.ops.is_draining() {
        return plain(StatusCode::SERVICE_UNAVAILABLE, "{\"status\":\"draining\"}");
    }
    // The process is ready when its default organisation is (or, when the
    // resolver has none, when at least one organisation is). One failing
    // organisation among several is reported in the body and in the
    // `parla_organisations_failing` metric, but does not make the process
    // not ready: the others keep serving.
    let orgs = st.orgs();
    if orgs.is_empty() {
        return plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "{\"status\":\"not_ready\",\"reason\":\"organisation\"}",
        );
    }
    let default = st.resolver.resolve(None, "/").map(|o| o.org_id);
    let mut failing: Vec<String> = vec![];
    let mut default_reason: Option<&'static str> = None;
    for org in &orgs {
        let reason = match st.read(org, |s| sql(s).schema_info()).await {
            Ok(info) if info.version >= latest_version() => continue,
            Ok(_) => "migrations",
            Err(_) => "database",
        };
        if default.as_deref() == Some(org.org_id.as_str()) {
            default_reason = Some(reason);
        }
        failing.push(org.org_id.clone());
    }
    let not_ready = |reason: &str| {
        plain_owned(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{{\"status\":\"not_ready\",\"reason\":\"{reason}\"}}"),
        )
    };
    if let Some(reason) = default_reason {
        return not_ready(reason);
    }
    if failing.len() == orgs.len() {
        return not_ready("database");
    }
    if failing.is_empty() {
        return plain(StatusCode::OK, "{\"status\":\"ready\"}");
    }
    let n = failing.len();
    failing.truncate(20);
    let ids = serde_json::to_string(&failing).unwrap_or_else(|_| "[]".into());
    plain_owned(
        StatusCode::OK,
        format!("{{\"status\":\"ready\",\"organisations_failing\":{n},\"failing\":{ids}}}"),
    )
}

fn plain_owned(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn token_ok(st: &AppState, h: &HeaderMap) -> bool {
    let Some(want) = st.ops.cfg.metrics_token.as_deref() else {
        return false;
    };
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| ct_eq_str(t.trim(), want))
}

fn not_found() -> Response {
    plain(
        StatusCode::NOT_FOUND,
        "{\"error\":{\"code\":\"not_found\",\"message\":\"No such path.\"}}",
    )
}

/// On the main listener `/metrics` exists only with a token, and only when no
/// separate listener is configured.
async fn metrics_main(State(st): State<Arc<AppState>>, h: HeaderMap) -> Response {
    if st.ops.cfg.metrics_token.is_none() || st.ops.cfg.metrics_listen.is_some() {
        return not_found();
    }
    if !token_ok(&st, &h) {
        let mut r = plain(
            StatusCode::UNAUTHORIZED,
            "{\"error\":{\"code\":\"unauthenticated\",\"message\":\"A metrics token is required.\"}}",
        );
        r.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return r;
    }
    render(&st).await
}

async fn metrics_separate(State(st): State<Arc<AppState>>, h: HeaderMap) -> Response {
    if st.ops.cfg.metrics_token.is_some() && !token_ok(&st, &h) {
        return plain(
            StatusCode::UNAUTHORIZED,
            "{\"error\":{\"code\":\"unauthenticated\",\"message\":\"A metrics token is required.\"}}",
        );
    }
    render(&st).await
}

async fn render(st: &Arc<AppState>) -> Response {
    let mut g = Gauges {
        open_sockets: st.fanout.socket_count(),
        fanout_queue_depth: st.fanout.queue_depth(),
        previews_attached: st
            .previews
            .attached
            .load(std::sync::atomic::Ordering::Relaxed),
        previews_dropped: st
            .previews
            .dropped
            .load(std::sync::atomic::Ordering::Relaxed),
        draining: st.ops.is_draining(),
        ..Gauges::default()
    };
    for org in st.orgs() {
        let Ok((bytes, jobs)) = st
            .read(&org, |s| {
                sql(s).read(|c| {
                    let bytes: i64 = c.query_row(
                        "SELECT COALESCE(SUM(size), 0) FROM files WHERE state IN ('uploaded', 'attached')",
                        [],
                        |r| r.get(0),
                    )?;
                    let jobs: i64 = c.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))?;
                    Ok((bytes.max(0) as u64, jobs.max(0) as u64))
                })
            })
            .await
        else {
            g.organisations_failing += 1;
            continue;
        };
        g.blob_bytes += bytes;
        g.jobs_pending += jobs;
    }
    let mut r = st.ops.metrics.render(&g).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Gives every request an id (returned in `X-Request-Id`), counts it and logs
/// one line: method, route template, status, duration and the id. The line
/// never has the query string, headers, body or the concrete path. This layer
/// wraps the matched routes, where the route template is known.
pub async fn request_layer(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    track(st, req, next, false).await
}

/// The outer layer: handles what the route layer never saw (no route
/// matched), as one `unmatched` series.
pub async fn outer_layer(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    track(st, req, next, true).await
}

async fn track(st: Arc<AppState>, req: Request, next: Next, outer: bool) -> Response {
    let started = Instant::now();
    let method = req.method().as_str().to_owned();
    let prefix = st.config.prefix();
    let route = match req.extensions().get::<MatchedPath>() {
        Some(p) => {
            let p = p.as_str();
            let p = if prefix.is_empty() {
                p
            } else {
                p.strip_prefix(prefix.as_str()).unwrap_or(p)
            };
            if p.is_empty() {
                "/".to_owned()
            } else {
                p.to_owned()
            }
        }
        None => "unmatched".to_owned(),
    };
    let mut resp = next.run(req).await;
    if outer && resp.headers().contains_key("x-request-id") {
        return resp;
    }
    let id = format!("req_{}", random_token(8));
    let status = resp.status().as_u16();
    let micros = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    if let Ok(v) = HeaderValue::from_str(&id) {
        resp.headers_mut().insert("x-request-id", v);
    }
    st.ops.metrics.request(&route, status, micros);
    let quiet = matches!(route.as_str(), "/healthz" | "/readyz" | "/metrics");
    st.ops.log.log(
        if quiet { Level::Debug } else { Level::Info },
        "request",
        &[("method", &method), ("route", &route), ("request_id", &id)],
        &[
            ("status", u64::from(status)),
            ("duration_ms", micros / 1000),
        ],
    );
    resp
}
