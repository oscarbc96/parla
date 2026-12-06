//! The rate-limit middleware: every request is classed, charged to
//! its credential and its address, and answered `429 rate_limited` with
//! `Retry-After` when over a limit.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use parla_protocol::ErrorCode;
use serde_json::json;

use super::error::ApiError;
use crate::ratelimit::{Class, Limited};
use crate::state::AppState;

fn limited(l: Limited, oauth_style: bool) -> Response {
    let mut r = if oauth_style {
        (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({
                "error": "rate_limited",
                "error_description": "Too many requests; wait and try again.",
            })),
        )
            .into_response()
    } else {
        ApiError::new(
            ErrorCode::RateLimited,
            "Too many requests; wait and try again.",
        )
        .with_detail(json!({
            "retry_after_s": l.retry_after_s,
            "class": l.class.name(),
        }))
        .into_response()
    };
    r.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_str(&l.retry_after_s.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    r
}

pub async fn limit(State(st): State<Arc<AppState>>, req: Request<Body>, next: Next) -> Response {
    let lim = &st.limiter;
    if !lim.config().enabled {
        return next.run(req).await;
    }
    let path = req.uri().path().to_owned();
    let class = lim.classify(req.method(), &path);
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split_once(' '))
        .filter(|(s, _)| s.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim().to_owned())
        .filter(|t| !t.is_empty());
    let addr = st.config.client_addr(
        req.extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip()),
        req.headers()
            .get("x-forwarded-for")
            .and_then(|h| h.to_str().ok()),
    );
    let hook = (class == Class::Webhook)
        .then(|| {
            let p = path
                .find("/v1/hooks/")
                .map_or("", |i| &path[i + "/v1/hooks/".len()..]);
            p.split('/').next().unwrap_or("").to_owned()
        })
        .filter(|h| !h.is_empty());
    let org = st
        .resolver
        .resolve(
            req.headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok()),
            &path,
        )
        .map(|o| o.org_id)
        .unwrap_or_default();
    match lim.check(
        class,
        &org,
        bearer.as_deref(),
        &addr,
        hook.as_deref(),
        st.clock.now_us(),
    ) {
        Ok(()) => next.run(req).await,
        Err(l) => {
            let oauth = class == Class::Auth && !path.contains("/v1/");
            limited(l, oauth)
        }
    }
}
