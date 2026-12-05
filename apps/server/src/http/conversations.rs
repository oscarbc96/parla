//! Conversation endpoints (protocol 8.6).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_protocol::{
    Conversation, CreateConversation, ErrorCode, Id, InviteMembers, OpenDirect, Page,
};
use serde::Deserialize;

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::services::policy;
use crate::state::AppState;
use crate::store::sql;

#[derive(Deserialize, Default)]
pub struct ListParams {
    filter: Option<String>,
    archived: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListParams>,
) -> ApiResult<Json<Page<Conversation>>> {
    let u = auth.user().to_owned();
    let joinable = match q.filter.as_deref() {
        None | Some("") => false,
        Some("joinable") => true,
        Some(_) => return Err(ApiError::field("filter", "Unknown filter.")),
    };
    if !joinable && (q.archived.is_some() || q.sort.is_some() || q.order.is_some()) {
        return Err(ApiError::field(
            "filter",
            "archived, sort and order apply to filter=joinable.",
        ));
    }
    if joinable {
        let (items, next_cursor) = st
            .read(&auth.org, move |s| {
                sql(s).browse_channels(
                    &w,
                    &u,
                    q.query.as_deref(),
                    crate::store::BrowseOptions {
                        archived: q.archived.as_deref(),
                        sort: q.sort.as_deref(),
                        order: q.order.as_deref(),
                    },
                    q.cursor.as_deref(),
                    q.limit,
                )
            })
            .await?;
        return Ok(Json(Page { items, next_cursor }));
    }
    let mut items = st
        .read(&auth.org, move |s| s.list_conversations(&w, &u))
        .await?;
    if let Some(needle) = q
        .query
        .as_deref()
        .map(str::to_lowercase)
        .filter(|n| !n.is_empty())
    {
        items.retain(|c| {
            c.name
                .as_deref()
                .is_some_and(|n| n.to_lowercase().contains(&needle))
        });
    }
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateConversation>,
) -> ApiResult<(StatusCode, Json<Conversation>)> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    let p = policy::policies_for(&role);
    let private = req.kind.as_ref().is_some_and(|k| k.as_str() == "private");
    let key = if private {
        "create_private"
    } else {
        "create_channel"
    };
    if !p.can(key) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Your role may not create conversations.",
        )
        .with_policy(key));
    }
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| match req.template_id.clone() {
            Some(t) => crate::store::sql(s).create_conversation_from_template(&w, &u, req, &t),
            None => s.create_conversation(&w, &u, req),
        })
        .await?;
    Ok((StatusCode::CREATED, Json(c.value)))
}

pub async fn direct(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<OpenDirect>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    // No other user means a conversation with yourself (notes to self).
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| s.open_direct(&w, &u, &req.user_ids))
        .await?;
    Ok(Json(c.value))
}

pub async fn join(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| s.join_conversation(&w, &u, &c))
        .await?;
    Ok(Json(r.value))
}

pub async fn leave(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| s.leave_conversation(&w, &u, &c))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct MembersParams {
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn members(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Q(q): Q<MembersParams>,
) -> ApiResult<Json<Page<Id>>> {
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let (items, next_cursor) = st
        .read(&auth.org, move |s| {
            sql(s).conversation_members_page(&w, &u, &c, q.cursor.as_deref(), q.limit, admin_ok)
        })
        .await?;
    Ok(Json(Page { items, next_cursor }))
}

pub async fn invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<InviteMembers>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    if req.user_ids.is_empty() {
        return Err(ApiError::field(
            "user_ids",
            "At least one user is required.",
        ));
    }
    let role = workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (w2, u2, c2) = (w.clone(), u.clone(), c.clone());
    let admin_ok = auth.has_scope("admin");
    // An admin may add people to a channel they are not in; the store judges
    // who may, so a failed read here is no refusal.
    let conv = st
        .read(&auth.org, move |s| s.get_conversation(&w2, &u2, &c2))
        .await;
    let private = match conv {
        Ok(c) => c.kind.as_str() == "private",
        Err(_) if admin_ok => false,
        Err(e) => return Err(ApiError::from(e)),
    };
    if private && !policy::policies_for(&role).can("invite") {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Your role may not invite people to private channels.",
        )
        .with_policy("invite"));
    }
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).add_members_scoped(&w, &u, &c, &req.user_ids, admin_ok)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn remove_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, target)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).remove_member_scoped(&w, &u, &c, &target, admin_ok)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
