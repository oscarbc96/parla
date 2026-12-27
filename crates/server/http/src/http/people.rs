//! People endpoints (protocol 9.1): directory, profiles, status, presence,
//! do not disturb, user groups, workspace profile settings and deactivation.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use protocol::{
    CreateUserGroup, Dnd, Id, InviteMembers, Member, MemberProfile, Page, PatchProfile,
    PatchUserGroup, Presence, PresenceSetting, PutDnd, Status, UserGroup,
};
use serde::Deserialize;

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q, RawJson};
use crate::state::AppState;
use crate::store::sql;

fn split_ids(raw: &str, field: &str) -> ApiResult<Vec<String>> {
    let ids: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if ids.len() > 100 {
        return Err(ApiError::field(field, "At most 100 ids."));
    }
    Ok(ids)
}

// ---------------------------------------------------------------- directory

#[derive(Deserialize, Default)]
pub struct MembersParams {
    ids: Option<String>,
    query: Option<String>,
    group: Option<String>,
    role: Option<String>,
    email: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn members(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<MembersParams>,
) -> ApiResult<Json<Page<Member>>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    if let Some(email) = q.email {
        // A token needs the scope whether or not the address exists.
        auth.require_named(&["users_email_read"])?;
        let access = auth.email_access();
        let items = st
            .read(&auth.org, move |s| {
                sql(s).find_member_by_email(&w, &u, &email, access)
            })
            .await?;
        return Ok(Json(Page {
            items,
            next_cursor: None,
        }));
    }
    let email_access = auth.email_access();
    if let Some(raw) = q.ids {
        let ids = split_ids(&raw, "ids")?;
        let items = st
            .read(&auth.org, move |s| sql(s).lookup_members(&w, &u, &ids))
            .await?;
        return Ok(Json(Page {
            items,
            next_cursor: None,
        }));
    }
    let (items, next_cursor) = st
        .read(&auth.org, move |s| {
            sql(s).search_members(
                &w,
                &u,
                q.query.as_deref().unwrap_or(""),
                crate::store::PeopleFilter {
                    group: q.group.as_deref(),
                    role: q.role.as_deref(),
                    email: email_access,
                },
                q.cursor.as_deref(),
                q.limit,
            )
        })
        .await?;
    Ok(Json(Page { items, next_cursor }))
}

pub async fn profile(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, user)): P<(String, String)>,
) -> ApiResult<Json<MemberProfile>> {
    let u = auth.user().to_owned();
    let mut p = st
        .read(&auth.org, move |s| sql(s).member_profile(&w, &u, &user))
        .await?;
    if !auth.may_see_email() {
        p.email = None;
    }
    Ok(Json(p))
}

// ---------------------------------------------------------------- me

pub async fn patch_profile(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<PatchProfile>,
) -> ApiResult<Json<MemberProfile>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| sql(s).patch_profile(&u, req))
        .await?;
    let mut p = c.value;
    if !auth.may_see_email() {
        p.email = None;
    }
    Ok(Json(p))
}

pub async fn put_status(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    RawJson(body): RawJson,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let status: Option<Status> = serde_json::from_value(body)
        .map_err(|_| ApiError::invalid("The body is a status or null."))?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).set_status(&u, status))
        .await?;
    // A new expiry may be earlier than the one the timer sleeps for.
    st.people.expiry.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

pub async fn put_presence(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<Presence>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let away = match req.setting {
        PresenceSetting::Auto => false,
        PresenceSetting::Away => true,
        PresenceSetting::Other(_) => {
            return Err(ApiError::field("setting", "The setting is auto or away."));
        }
    };
    let u = auth.user().to_owned();
    let u2 = u.clone();
    st.read(&auth.org, move |s| {
        sql(s).set_presence_setting(&u2, if away { "away" } else { "auto" })
    })
    .await?;
    st.people.presence.away_changed(&auth.org.org_id, &u, away);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_dnd(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Dnd>> {
    let u = auth.user().to_owned();
    Ok(Json(st.read(&auth.org, move |s| sql(s).dnd(&u)).await?))
}

pub async fn get_preferences(
    State(st): State<Arc<AppState>>,
    auth: Authed,
) -> ApiResult<Json<serde_json::Value>> {
    let u = auth.user().to_owned();
    let p = st
        .read(&auth.org, move |s| sql(s).user_preferences(&u))
        .await?;
    Ok(Json(serde_json::json!({ "preferences": p })))
}

pub async fn patch_preferences(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| sql(s).patch_user_preferences(&u, &req))
        .await?;
    Ok(Json(serde_json::json!({ "preferences": c.value })))
}

pub async fn put_dnd(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<PutDnd>,
) -> ApiResult<Json<Dnd>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| sql(s).put_dnd(&u, req))
        .await?;
    Ok(Json(c.value))
}

#[derive(Deserialize, Default)]
pub struct DndParams {
    users: Option<String>,
}

pub async fn dnd_of_users(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<DndParams>,
) -> ApiResult<Json<BTreeMap<Id, Dnd>>> {
    workspace_role(&st, &auth, &w).await?;
    let raw = q
        .users
        .ok_or_else(|| ApiError::field("users", "users is required."))?;
    let ids = split_ids(&raw, "users")?;
    if ids.is_empty() {
        return Err(ApiError::field("users", "users is required."));
    }
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).dnd_of_users(&w, &u, &ids))
            .await?,
    ))
}

// ---------------------------------------------------------------- user groups

pub async fn user_groups(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Page<UserGroup>>> {
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).user_groups(&w, &u))
        .await?;
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

pub async fn user_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<UserGroup>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).user_group(&w, &u, &id))
            .await?,
    ))
}

pub async fn create_user_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateUserGroup>,
) -> ApiResult<(StatusCode, Json<UserGroup>)> {
    auth.require_write()?;
    let admin_ok = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).create_user_group(&w, &u, req, admin_ok)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(c.value)))
}

pub async fn patch_user_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchUserGroup>,
) -> ApiResult<Json<UserGroup>> {
    auth.require_write()?;
    let admin_ok = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).patch_user_group(&w, &u, &id, req, admin_ok)
        })
        .await?;
    Ok(Json(c.value))
}

pub async fn delete_user_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_user_group(&w, &u, &id, admin)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_user_group_members(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<InviteMembers>,
) -> ApiResult<Json<UserGroup>> {
    auth.require_write()?;
    let admin_ok = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).add_user_group_members(&w, &u, &id, &req.user_ids, admin_ok)
        })
        .await?;
    Ok(Json(c.value))
}

pub async fn remove_user_group_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, user)): P<(String, String, String)>,
) -> ApiResult<Json<UserGroup>> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).remove_user_group_member(&w, &u, &id, &user, admin)
        })
        .await?;
    Ok(Json(c.value))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{delete, get, patch, post, put};
    axum::Router::new()
        .route("/v1/workspaces/{w}/members", get(members))
        .route("/v1/workspaces/{w}/members/{u}/profile", get(profile))
        .route("/v1/me/profile", patch(patch_profile))
        .route("/v1/me/status", put(put_status))
        .route("/v1/me/presence", put(put_presence))
        .route("/v1/me/dnd", get(get_dnd).put(put_dnd))
        .route(
            "/v1/me/preferences",
            get(get_preferences).patch(patch_preferences),
        )
        .route("/v1/workspaces/{w}/dnd", get(dnd_of_users))
        .route(
            "/v1/workspaces/{w}/user-groups",
            get(user_groups).post(create_user_group),
        )
        .route(
            "/v1/workspaces/{w}/user-groups/{id}",
            get(user_group)
                .patch(patch_user_group)
                .delete(delete_user_group),
        )
        .route(
            "/v1/workspaces/{w}/user-groups/{id}/members",
            post(add_user_group_members),
        )
        .route(
            "/v1/workspaces/{w}/user-groups/{id}/members/{u}",
            delete(remove_user_group_member),
        )
}
