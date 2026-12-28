//! Records administrative requests that were refused for lack of a role or of
//! a token scope (`denied` in the action records).
//!
//! It sits around the few routes that write an administrative record and
//! looks at the answer: only a `403` to a signed-in caller is of interest. The
//! answer itself never changes and never waits for the record, which a task of
//! its own writes.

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
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::extract::Caller;
use crate::auth::pat;
use crate::ops::log::Level;
use crate::state::AppState;
use crate::store::{
    AdminRequest, AskedConversation, AskedSettings, RefusedCaller, Thing, known, refused_digest,
    sql,
};

/// How long to wait for the rest of a body the handler did not read.
const BODY_WAIT: Duration = Duration::from_secs(5);

/// Records under way at once, the one being written and those that wait for it;
/// over it a record is dropped.
const MAX_WRITES: u32 = 4;

/// The records being written after their answer was sent.
pub struct Writes {
    slots: Arc<Semaphore>,
    /// Held to write one: those that wait hold no connection of the store.
    turn: tokio::sync::Mutex<()>,
    /// Records dropped since the last warning. Slots are taken and given back
    /// under this lock, so the write that ends last always sees the count.
    dropped: Mutex<u64>,
}

impl Default for Writes {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_WRITES as usize)),
            turn: Default::default(),
            dropped: Mutex::new(0),
        }
    }
}

impl Writes {
    /// A place for one more write, or `None` (and counted) when all are taken.
    fn begin(&self) -> Option<OwnedSemaphorePermit> {
        let mut dropped = self.dropped.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = self.slots.clone().try_acquire_owned().ok();
        if slot.is_none() {
            *dropped += 1;
        }
        slot
    }

    /// Gives a place back and warns once of what was dropped meanwhile.
    fn end(&self, slot: OwnedSemaphorePermit, log: &crate::ops::log::Logger) {
        let mut dropped = self.dropped.lock().unwrap_or_else(PoisonError::into_inner);
        let count = std::mem::take(&mut *dropped);
        if count > 0 {
            log.log(
                Level::Warn,
                "refused administrative requests were not recorded, too many at once",
                &[],
                &[("count", count)],
            );
        }
        drop(slot);
    }

    /// The drain ended: warns of the records that are lost with the process,
    /// the waiting ones and the dropped ones.
    pub fn abandon(&self, log: &crate::ops::log::Logger) {
        let mut dropped = self.dropped.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting = (MAX_WRITES as usize).saturating_sub(self.slots.available_permits());
        let count = std::mem::take(&mut *dropped) + waiting as u64;
        if count > 0 {
            log.log(
                Level::Warn,
                "refused administrative requests were not recorded, the drain ended first",
                &[],
                &[("count", count)],
            );
        }
    }

    /// Waits until no write is under way.
    pub async fn idle(&self) {
        let _all = self.slots.acquire_many(MAX_WRITES).await;
    }
}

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
    /// A change to the security of someone's account: the action it records.
    Account(&'static str),
    NewConversation,
    Conversation,
    ConversationDeletion,
    /// A built-in command; only `rename` and `archive` record something.
    Command,
    NewInvite,
    NewWebhook,
    Approval,
    /// The action it records and the kind of the thing it makes.
    New(&'static str, &'static str),
    /// The same for what it does to a thing that is there.
    Thing(&'static str, &'static str),
    /// The same for a change of its values, and their names in the body.
    Patch(&'static str, &'static str, &'static [&'static str]),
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
            (
                "POST",
                "/v1/workspaces/{w}/admin/members/{u}/sign-out" | "/v1/admin/accounts/{u}/sign-out",
            ) => Self::Account("account.signed_out"),
            ("POST", "/v1/workspaces/{w}/admin/members/{u}/force-password-reset") => {
                Self::Account("password.reset_required")
            }
            (
                "POST",
                "/v1/workspaces/{w}/admin/members/{u}/reset-second-factor"
                | "/v1/admin/accounts/{u}/reset-second-factor",
            ) => Self::Account("second_factor.reset"),
            _ => return Self::of_thing(method, route),
        })
    }

    /// [`of`](Self::of) for what a workspace has, and the workspace itself.
    fn of_thing(method: &str, route: &str) -> Option<Self> {
        let path = match route {
            "/v1/admin/invites/{id}/resend" => "/admin/invites/{id}/resend",
            "/v1/me/app-grants/{id}" => "/app-grants/{id}",
            "/v1/admin/workspaces" if method == "POST" => {
                return Some(Self::New("workspace.created", "workspace"));
            }
            "/v1/admin/workspaces/{w}" if method == "DELETE" => {
                return Some(Self::Thing("workspace.deleted", "workspace"));
            }
            "/v1/admin/workspaces/{w}/restore" => {
                return Some(Self::Thing("workspace.restored", "workspace"));
            }
            _ => route.strip_prefix("/v1/workspaces/{w}")?,
        };
        Some(match (method, path) {
            ("POST", "/conversations") => Self::NewConversation,
            ("PATCH", "/conversations/{c}") => Self::Conversation,
            ("DELETE", "/conversations/{c}") => Self::ConversationDeletion,
            ("POST", "/commands/{name}/invoke") => Self::Command,
            ("POST", "/admin/invites") => Self::NewInvite,
            ("DELETE", "/admin/invites/{id}") => Self::Thing("invite.revoked", "invite"),
            ("POST", "/admin/invites/{id}/resend") => Self::Thing("invite.resent", "invite"),
            ("POST", "/invite-requests/{id}/approve") => {
                Self::Thing("invite_request.approved", "invite_request")
            }
            ("POST", "/invite-requests/{id}/deny") => {
                Self::Thing("invite_request.denied", "invite_request")
            }
            ("POST", "/integrations/requests/{id}/approve") => {
                Self::Thing("app_request.approved", "app_request")
            }
            ("POST", "/integrations/requests/{id}/deny") => {
                Self::Thing("app_request.denied", "app_request")
            }
            ("POST", "/integrations/clients") => Self::New("app.created", "app"),
            ("PATCH", "/integrations/clients/{id}") => {
                Self::Patch("app.scopes_narrowed", "app", &["scopes"])
            }
            ("DELETE", "/integrations/clients/{id}") => Self::Thing("app.deleted", "app"),
            ("POST", "/integrations/clients/{id}/rotate") => {
                Self::Thing("app.secret_rotated", "app")
            }
            ("PUT", "/integrations/clients/{id}/approval") => Self::Approval,
            ("DELETE", "/integrations/{id}") => Self::Thing("app.uninstalled", "installation"),
            ("DELETE", "/app-grants/{id}") => Self::Thing("app.access_revoked", "grant"),
            ("POST", "/bots") => Self::New("bot.created", "bot"),
            ("PATCH", "/bots/{id}") => Self::Patch(
                "bot.updated",
                "bot",
                &["display_name", "description", "avatar_file"],
            ),
            ("DELETE", "/bots/{id}") => Self::Thing("bot.deleted", "bot"),
            ("POST", "/bots/{id}/takeover") => Self::Thing("bot.taken_over", "bot"),
            ("POST", "/bots/{id}/tokens") => Self::New("token.created", "token"),
            // The first of its two records: the old token goes.
            ("POST", "/bots/{id}/tokens/{tid}/rotate") | ("DELETE", "/bots/{id}/tokens/{tid}") => {
                Self::Thing("token.revoked", "token")
            }
            ("POST", "/webhooks") => Self::NewWebhook,
            ("PATCH", "/webhooks/{id}") => Self::Patch("webhook.renamed", "webhook", &["name"]),
            ("DELETE", "/webhooks/{id}") => Self::Thing("webhook.revoked", "webhook"),
            ("POST", "/webhooks/{id}/rotate") => Self::Thing("webhook.secret_rotated", "webhook"),
            ("POST", "/subscriptions") => Self::New("subscription.created", "subscription"),
            ("PATCH", "/subscriptions/{id}") => Self::Patch(
                "subscription.changed",
                "subscription",
                &["events", "url", "enabled"],
            ),
            ("DELETE", "/subscriptions/{id}") => {
                Self::Thing("subscription.deleted", "subscription")
            }
            ("POST", "/subscriptions/{id}/rotate") => {
                Self::Thing("subscription.secret_rotated", "subscription")
            }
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
                | Self::NewConversation
                | Self::Conversation
                | Self::Command
                | Self::NewInvite
                | Self::NewWebhook
                | Self::Approval
                | Self::Patch(..)
        )
    }

    /// What was asked for; nothing when the body does not say. It keeps ids,
    /// role names, setting names and digests, nothing else the caller sent.
    fn requests(self, param: impl Fn(&str) -> String, body: &Value) -> Vec<AdminRequest> {
        let command = param("name").to_lowercase();
        let param = |key: &str| known(&param(key));
        let text = |key: &str| body[key].as_str().map(known);
        let asked = || AskedSettings::of(body);
        let (ws, user) = (param("w"), param("u"));
        let thing = |action: &'static str, kind: &'static str| Thing {
            action,
            kind,
            // These say no workspace, or one the caller has just left.
            ws: (!matches!(action, "workspace.created" | "workspace.restored"))
                .then(|| param("w"))
                .filter(|w| w != "unknown"),
            id: Some(param(match kind {
                "token" => "tid",
                "workspace" => "w",
                _ => "id",
            })),
            of: (kind == "token").then(|| ("bot", param("id"))),
            word: None,
            // Only a deleted workspace is restored.
            asked: (action == "workspace.restored")
                .then(|| ("deleted", refused_digest(&false.into())))
                .into_iter()
                .collect(),
        };
        let new = |action, kind, word| Thing {
            id: None,
            word,
            ..thing(action, kind)
        };
        let word = |key: &str, or: &str, all: &[&str]| {
            let word = text(key).unwrap_or_else(|| or.to_owned());
            all.contains(&word.as_str()).then_some(word)
        };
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
                let guest = AdminRequest::Guest {
                    ws: param("w"),
                    user: param("u"),
                    expires: body.get("guest_expires").map(Value::as_u64),
                    kind: text("guest_kind"),
                };
                let guest = body
                    .get("guest_expires")
                    .or(body.get("guest_kind"))
                    .map(|_| guest);
                role.into_iter().chain(active).chain(guest).collect()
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
            Self::WorkspaceSettings => vec![AdminRequest::WorkspaceSettings { ws, asked: asked() }],
            Self::OrgSettings => vec![AdminRequest::OrgSettings { asked: asked() }],
            Self::Account(action) => vec![AdminRequest::Account { action, ws, user }],
            Self::Conversation | Self::ConversationDeletion => vec![AdminRequest::Conversation {
                ws,
                conversation: param("c"),
                asked: matches!(self, Self::Conversation).then(|| AskedConversation::of(body)),
            }],
            Self::Command => asked_by_command(&command, body["text"].as_str().unwrap_or_default())
                .map(|change| AdminRequest::Conversation {
                    ws,
                    conversation: text("conversation").unwrap_or_else(|| known("")),
                    asked: Some(AskedConversation::of(&change)),
                })
                .into_iter()
                .collect(),
            Self::NewConversation => word("kind", "channel", &["channel", "private"])
                .map(|k| new("conversation.created", "conversation", Some(("kind", k))))
                .map(AdminRequest::Thing)
                .into_iter()
                .collect(),
            Self::NewInvite => word("role", "member", &["member", "admin", "guest"])
                .map(|r| new("invite.created", "invite", Some(("role", r))))
                .map(AdminRequest::Thing)
                .into_iter()
                .collect(),
            Self::NewWebhook => vec![AdminRequest::Thing(Thing {
                of: text("conversation").map(|c| ("conversation", c)),
                ..new("webhook.created", "webhook", None)
            })],
            Self::New(action, kind) => vec![AdminRequest::Thing(new(action, kind, None))],
            Self::Thing(action, kind) => vec![AdminRequest::Thing(thing(action, kind))],
            Self::Approval => body["approved"]
                .as_bool()
                .map(|approved| {
                    let action = if approved {
                        "app.approved"
                    } else {
                        "app.unapproved"
                    };
                    AdminRequest::Thing(Thing {
                        asked: vec![("approved", refused_digest(&approved.into()))],
                        ..thing(action, "app")
                    })
                })
                .into_iter()
                .collect(),
            Self::Patch(action, kind, fields) => {
                // The scopes of a bot are a change of their own.
                let scopes = body["scopes"].as_array().filter(|_| *kind == "bot");
                let scopes = scopes.map(|s| {
                    AdminRequest::Thing(Thing {
                        asked: vec![("scopes", asked_scopes(s))],
                        ..thing("bot.scopes_narrowed", "bot")
                    })
                });
                let asked: Vec<_> = fields
                    .iter()
                    .filter_map(|f| Some((*f, refused_digest(body.get(*f)?))))
                    .collect();
                let rest = (!asked.is_empty()).then(|| {
                    AdminRequest::Thing(Thing {
                        asked,
                        ..thing(action, kind)
                    })
                });
                scopes.into_iter().chain(rest).collect()
            }
        }
    }
}

/// The scopes a refused request wants a bot to keep, as a digest: valid, each
/// once and sorted, as the store has those it holds.
fn asked_scopes(asked: &[Value]) -> String {
    let named: Vec<String> = asked
        .iter()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect();
    let mut keep = pat::normalize(&named).unwrap_or_default();
    keep.sort_unstable();
    refused_digest(&keep.into())
}

/// The change of a conversation the built-in command `name` asks for, as the
/// body of the request for it; `None` for one that records nothing.
fn asked_by_command(name: &str, text: &str) -> Option<Value> {
    match name {
        "rename" => Some(json!({ "name": text.trim().trim_start_matches('#') })),
        "archive" => Some(json!({ "is_archived": true })),
        _ => None,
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
    let source_ip = st.config.client_ip(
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
    let requests = kind.requests(param, &body);
    if requests.is_empty() {
        return response;
    }
    let Some(slot) = st.refused.begin() else {
        return response;
    };
    let who = RefusedCaller {
        user: principal.user_id,
        device: principal.device_id,
        source_ip,
    };
    tokio::spawn(async move {
        let turn = st.refused.turn.lock().await;
        let written = st
            .commit(&org, move |s| sql(s).record_refused(&who, &requests))
            .await;
        drop(turn);
        if written.is_err() {
            st.ops.log.log(
                Level::Warn,
                "a refused administrative request was not recorded",
                &[],
                &[],
            );
        }
        st.refused.end(slot, &st.ops.log);
    });
    response
}
