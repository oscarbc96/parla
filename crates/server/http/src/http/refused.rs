//! Records administrative requests that were refused for lack of a role or of
//! a token scope (`denied` in the action records).
//!
//! It sits around the few routes that write an administrative record and
//! looks at the answer: only a `403` to a signed-in caller is of interest. The
//! answer itself never changes.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{ConnectInfo, FromRequestParts, MatchedPath, RawPathParams, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use futures_util::StreamExt;
use futures_util::stream::poll_fn;
use serde_json::Value;

use super::extract::Caller;
use crate::ops::log::Level;
use crate::state::AppState;
use crate::store::{AdminRequest, RefusedCaller, sql};

/// How long to wait for the rest of a body the handler did not read.
const BODY_WAIT: Duration = Duration::from_secs(5);

/// Puts the layer around `routes`.
pub fn recorded(state: &Arc<AppState>, routes: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    routes.layer(axum::middleware::from_fn_with_state(state.clone(), layer))
}

/// The requests that write an administrative record when they are allowed.
#[derive(Clone, Copy)]
enum Kind {
    Member,
    ConversationRole,
    Removal,
    Leaving,
    Transfer,
    Deactivate,
    Reactivate,
    WorkspaceSettings,
    OrgSettings,
}

impl Kind {
    /// `route`: the matched pattern without the public URL's path prefix.
    fn of(method: &str, route: &str) -> Option<Self> {
        Some(match (method, route) {
            ("PATCH", "/v1/workspaces/{w}/admin/members/{u}") => Self::Member,
            ("DELETE", "/v1/workspaces/{w}/admin/members/{u}") => Self::Removal,
            ("PATCH", "/v1/workspaces/{w}/conversations/{c}/members/{u}") => Self::ConversationRole,
            ("POST", "/v1/workspaces/{w}/leave") => Self::Leaving,
            ("POST", "/v1/workspaces/{w}/admin/transfer-ownership") => Self::Transfer,
            ("POST", "/v1/admin/accounts/{u}/deactivate") => Self::Deactivate,
            ("POST", "/v1/admin/accounts/{u}/reactivate") => Self::Reactivate,
            ("PATCH", "/v1/workspaces/{w}/settings") => Self::WorkspaceSettings,
            ("PATCH", "/v1/admin/org") => Self::OrgSettings,
            _ => return None,
        })
    }

    fn has_body(self) -> bool {
        matches!(
            self,
            Self::Member
                | Self::ConversationRole
                | Self::Transfer
                | Self::WorkspaceSettings
                | Self::OrgSettings
        )
    }

    /// What was asked for; nothing when the body does not say.
    fn requests(self, param: impl Fn(&str) -> String, body: Value) -> Vec<AdminRequest> {
        let text = |key: &str| body[key].as_str().map(str::to_owned);
        let (ws, user) = (param("w"), param("u"));
        match self {
            Self::Member => {
                let role = text("role").map(|role| AdminRequest::Role {
                    ws: ws.clone(),
                    user: user.clone(),
                    role,
                });
                let active =
                    body["deactivated"]
                        .as_bool()
                        .map(|deactivated| AdminRequest::Deactivation {
                            ws: Some(ws),
                            user,
                            deactivated,
                        });
                role.into_iter().chain(active).collect()
            }
            Self::ConversationRole => text("role")
                .map(|role| AdminRequest::ConversationRole {
                    ws,
                    conversation: param("c"),
                    user,
                    role,
                })
                .into_iter()
                .collect(),
            Self::Transfer => text("user_id")
                .map(|user| AdminRequest::Transfer { ws, user })
                .into_iter()
                .collect(),
            Self::Removal => vec![AdminRequest::Removal { ws, user }],
            Self::Leaving => vec![AdminRequest::Leaving { ws }],
            Self::Deactivate | Self::Reactivate => vec![AdminRequest::Deactivation {
                ws: None,
                user,
                deactivated: matches!(self, Self::Deactivate),
            }],
            Self::WorkspaceSettings => vec![AdminRequest::WorkspaceSettings { ws, patch: body }],
            Self::OrgSettings => vec![AdminRequest::OrgSettings { patch: body }],
        }
    }
}

/// A request body that keeps what was read of it. It is read no earlier than
/// without this layer, so a caller who is not signed in cannot fill memory.
struct Tee {
    body: BodyDataStream,
    seen: Vec<u8>,
    /// `Some(true)` once all of it was read, `Some(false)` when it failed.
    ended: Option<bool>,
}

impl Tee {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes, axum::Error>>> {
        if self.ended.is_some() {
            return Poll::Ready(None);
        }
        let next = ready!(self.body.poll_next_unpin(cx));
        match &next {
            Some(Ok(chunk)) => self.seen.extend_from_slice(chunk),
            Some(Err(_)) => self.ended = Some(false),
            None => self.ended = Some(true),
        }
        Poll::Ready(next)
    }
}

type SharedTee = Arc<Mutex<Tee>>;

fn poll_tee(tee: &SharedTee, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes, axum::Error>>> {
    tee.lock().unwrap_or_else(PoisonError::into_inner).poll(cx)
}

/// The JSON of a body, reading what the handler left of it, up to `max` bytes.
async fn json_of(tee: SharedTee, max: usize) -> Option<Value> {
    let rest = async {
        let mut chunks = poll_fn(|cx| poll_tee(&tee, cx));
        loop {
            if tee
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .seen
                .len()
                > max
            {
                return;
            }
            if chunks.next().await.is_none() {
                return;
            }
        }
    };
    tokio::time::timeout(BODY_WAIT, rest).await.ok()?;
    let tee = tee.lock().unwrap_or_else(PoisonError::into_inner);
    if tee.ended != Some(true) || tee.seen.len() > max {
        return None;
    }
    serde_json::from_slice(&tee.seen).ok()
}

async fn layer(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let prefix = st.config.prefix();
    let kind = req.extensions().get::<MatchedPath>().and_then(|p| {
        let p = p.as_str();
        Kind::of(
            req.method().as_str(),
            p.strip_prefix(prefix.as_str()).unwrap_or(p),
        )
    });
    let Some(kind) = kind else {
        return next.run(req).await;
    };
    let (mut parts, body) = req.into_parts();
    let params: Vec<(String, String)> = RawPathParams::from_request_parts(&mut parts, &())
        .await
        .map(|p| {
            p.iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let addr = st.config.client_addr(
        parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip()),
        parts
            .headers
            .get("x-forwarded-for")
            .and_then(|h| h.to_str().ok()),
    );
    let caller = Caller::default();
    parts.extensions.insert(caller.clone());
    let (body, tee) = if kind.has_body() {
        let tee: SharedTee = Arc::new(Mutex::new(Tee {
            body: body.into_data_stream(),
            seen: vec![],
            ended: None,
        }));
        let read = tee.clone();
        let body = Body::from_stream(poll_fn(move |cx| poll_tee(&read, cx)));
        (body, Some(tee))
    } else {
        (body, None)
    };

    let response = next.run(Request::from_parts(parts, body)).await;

    if response.status() != StatusCode::FORBIDDEN {
        return response;
    }
    let Some((org, principal)) = caller.0.get().cloned() else {
        return response;
    };
    let body = match tee {
        Some(tee) => json_of(tee, st.config.max_body_bytes()).await,
        None => Some(Value::Null),
    };
    let Some(body) = body else {
        return response;
    };
    let param = |key: &str| {
        let found = params.iter().find(|(k, _)| k == key);
        found.map(|(_, v)| v.clone()).unwrap_or_default()
    };
    let requests = kind.requests(param, body);
    if requests.is_empty() {
        return response;
    }
    let who = RefusedCaller {
        user: principal.user_id,
        device: principal.device_id,
        // An IPv6 client is known by its /64 network.
        source_ip: addr
            .strip_suffix("/64")
            .unwrap_or(addr.as_str())
            .parse()
            .ok(),
    };
    let written = st
        .commit(&org, move |s| sql(s).record_refused(&who, &requests))
        .await;
    if written.is_err() {
        st.ops.log.log(
            Level::Warn,
            "a refused administrative request was not recorded",
            &[],
            &[],
        );
    }
    response
}
