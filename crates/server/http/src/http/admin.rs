//! Administration (protocol 11): workspace settings, member management,
//! roles, ownership, several workspaces. Every call needs scope `admin`
//! (except reading the settings) and a sufficient role, which the store
//! checks inside the same transaction as the change.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_server_ext::{Actor, NewAction};
use protocol::{ErrorCode, Member};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q, RawJson, SourceIp};
use crate::auth::tokens::sha256_hex;
use crate::realtime::WsKey;
use crate::state::AppState;
use crate::store::{MemberChange, MemberFilter, files_of, sql};

/// `403` unless the token carries scope `admin`.
pub(super) fn admin_scope(auth: &Authed) -> ApiResult<()> {
    if auth
        .principal
        .scope
        .split_whitespace()
        .any(|s| s == "admin")
    {
        Ok(())
    } else {
        Err(ApiError::needs_admin_scope())
    }
}

pub async fn get_settings(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).workspace_settings_full(&w, &u))
            .await?,
    ))
}

pub async fn patch_settings(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    RawJson(body): RawJson,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    admin_scope(&auth)?;
    // Guest link creation is a policy the settings page edits; name the
    // field when it is malformed.
    if let Some(v) = body.get("call_guest_links")
        && !matches!(v.as_str(), Some("off" | "admins" | "members"))
    {
        return Err(crate::http::ApiError::field(
            "call_guest_links",
            "call_guest_links is off, admins or members.",
        ));
    }
    if let Some(v) = body.get("call_webinars")
        && !matches!(v.as_str(), Some("off" | "admins" | "managers" | "members"))
    {
        return Err(crate::http::ApiError::field(
            "call_webinars",
            "call_webinars is off, admins, managers or members.",
        ));
    }
    if let Some(v) = body.get("call_guest_screen")
        && !v.is_boolean()
    {
        return Err(crate::http::ApiError::field(
            "call_guest_screen",
            "call_guest_screen is a boolean.",
        ));
    }
    // An allow list of email domains means something only when the address
    // is verified, which needs the mailer.
    if !st.auth.mailer().enabled()
        && (body.get("open_signup").is_some() || body.get("allowed_email_domains").is_some())
    {
        let (mode, doms) = st
            .read(&auth.org, |s| {
                Ok((
                    sql(s).auth_setting("signup")?,
                    sql(s).auth_setting("signup_domains")?,
                ))
            })
            .await?;
        let open = body
            .get("open_signup")
            .map_or(mode.as_deref() == Some("open"), |v| v == &Value::Bool(true));
        let listed = body.get("allowed_email_domains").map_or_else(
            || doms.as_deref().is_some_and(|d| !d.trim().is_empty()),
            |v| v.as_array().is_some_and(|a| !a.is_empty()),
        );
        if open && listed {
            return Err(crate::http::ApiError::field(
                "allowed_email_domains",
                "Open sign-up limited to email domains needs the server to send email, to check the address.",
            ));
        }
    }
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).patch_workspace_settings_full(&w, &u, &body)
        })
        .await?;
    Ok(Json(c.value))
}

#[derive(Deserialize, Default)]
pub struct MembersQuery {
    role: Option<String>,
    status: Option<String>,
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn members(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<MembersQuery>,
) -> ApiResult<Json<Value>> {
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let f = MemberFilter {
        role: q.role,
        status: q.status,
        query: q.query,
        cursor: q.cursor,
        limit: q.limit,
    };
    let c = st
        .commit(&auth.org, move |s| sql(s).admin_members(&w, &u, &f))
        .await?;
    let (items, next) = c.value;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

/// One CSV cell: a cell that starts with `=`, `+`, `-`, `@`, a tab or a
/// carriage return gets a leading apostrophe so a spreadsheet does not run it
/// as a formula; cells with a comma, quote or line break are quoted.
pub(crate) fn csv_cell(v: &str) -> String {
    let mut s = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{v}")
    } else {
        v.to_owned()
    };
    if s.contains([',', '"', '\n', '\r']) {
        s = format!("\"{}\"", s.replace('"', "\"\""));
    }
    s
}

const CSV_COLUMNS: [&str; 9] = [
    "id",
    "handle",
    "display_name",
    "email",
    "role",
    "status",
    "joined",
    "guest_expires",
    "guest_kind",
];

fn csv_lines(rows: &[Value]) -> String {
    let mut out = String::new();
    for r in rows {
        let cells: Vec<String> = CSV_COLUMNS
            .iter()
            .map(|c| match &r[*c] {
                Value::Null => String::new(),
                Value::String(s) => csv_cell(s),
                other => csv_cell(&other.to_string()),
            })
            .collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

/// The member list as CSV, an admin call. It is streamed a page at a time
/// (200 members), so memory stays bounded however large the workspace is.
pub async fn members_csv(
    State(st): State<Arc<AppState>>,
    method: axum::http::Method,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<MembersQuery>,
    SourceIp(ip): SourceIp,
) -> ApiResult<axum::response::Response> {
    use axum::body::{Body as AxBody, Bytes};
    use axum::http::header;
    admin_scope(&auth)?;
    let actor = auth.user().to_owned();
    let (role, status, query) = (q.role, q.status, q.query);
    let org = auth.org.clone();
    let fetch = {
        let (st, org, w, actor) = (st.clone(), org.clone(), w.clone(), actor.clone());
        move |cursor: Option<String>| {
            let (st, org, w, actor) = (st.clone(), org.clone(), w.clone(), actor.clone());
            let f = MemberFilter {
                role: role.clone(),
                status: status.clone(),
                query: query.clone(),
                cursor,
                limit: Some(200),
            };
            async move {
                st.commit(&org, move |s| sql(s).admin_members(&w, &actor, &f))
                    .await
                    .map(|c| c.value)
            }
        }
    };
    // The first page is read before the answer starts, so a refusal is an
    // ordinary error response.
    let (rows, next) = fetch(None).await?;
    let mut a = NewAction::new(
        "members.csv_downloaded",
        Actor::User(actor),
        "workspace",
        &w,
    );
    a.workspace = Some(w);
    a.source_ip = ip;
    // axum answers HEAD with the GET route; nothing is sent then.
    if method != axum::http::Method::HEAD {
        st.reads.csv(&org.org_id, a);
    }
    let head = format!("{}\r\n{}", CSV_COLUMNS.join(","), csv_lines(&rows));
    let stream = futures_util::stream::unfold(
        (Some(head), next, fetch),
        |(first, next, fetch)| async move {
            if let Some(h) = first {
                return Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(h)),
                    (None, next, fetch),
                ));
            }
            let cursor = next?;
            match fetch(Some(cursor)).await {
                Ok((rows, next)) => Some((Ok(Bytes::from(csv_lines(&rows))), (None, next, fetch))),
                Err(e) => Some((
                    Err(std::io::Error::other(e.to_string())),
                    (None, None, fetch),
                )),
            }
        },
    );
    let mut r = axum::response::Response::new(AxBody::from_stream(stream));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_static("attachment; filename=\"members.csv\""),
    );
    h.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(r)
}

pub async fn patch_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
    RawJson(body): RawJson,
) -> ApiResult<Json<Member>> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let Some(obj) = body.as_object() else {
        return Err(ApiError::invalid("The body must be an object."));
    };
    let mut ch = MemberChange::default();
    if let Some(r) = obj.get("role") {
        ch.role = Some(
            r.as_str()
                .ok_or_else(|| ApiError::field("role", "role must be a string."))?
                .to_owned(),
        );
    }
    if let Some(d) = obj.get("deactivated") {
        ch.deactivated = Some(
            d.as_bool()
                .ok_or_else(|| ApiError::field("deactivated", "deactivated must be a boolean."))?,
        );
    }
    match obj.get("guest_expires") {
        None => {}
        Some(Value::Null) => ch.guest_expires = Some(None),
        Some(v) => {
            ch.guest_expires = Some(Some(v.as_u64().ok_or_else(|| {
                ApiError::field("guest_expires", "guest_expires is a time or null.")
            })?));
        }
    }
    if let Some(k) = obj.get("guest_kind") {
        ch.guest_kind = Some(
            k.as_str()
                .ok_or_else(|| ApiError::field("guest_kind", "guest_kind must be a string."))?
                .to_owned(),
        );
    }
    for (k, slot) in [
        ("display_name", &mut ch.display_name),
        ("real_name", &mut ch.real_name),
        ("title", &mut ch.title),
        ("pronouns", &mut ch.pronouns),
        ("phone", &mut ch.phone),
    ] {
        match obj.get(k) {
            None => {}
            Some(Value::String(s)) => *slot = Some(s.clone()),
            Some(Value::Null) if k != "display_name" => *slot = Some(String::new()),
            Some(_) => return Err(ApiError::field(k, format!("{k} must be a string."))),
        }
    }
    let mailer = st.auth.mailer();
    if let Some(e) = obj.get("email") {
        let e = e
            .as_str()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| s.len() <= 254 && s.contains('@') && !s.contains(char::is_whitespace))
            .ok_or_else(|| ApiError::field("email", "email must be an address."))?;
        ch.email = Some(e);
        ch.email_pending = mailer.enabled();
    }
    if ch.role.is_none()
        && ch.deactivated.is_none()
        && ch.guest_expires.is_none()
        && ch.guest_kind.is_none()
        && ch.display_name.is_none()
        && ch.real_name.is_none()
        && ch.title.is_none()
        && ch.pronouns.is_none()
        && ch.phone.is_none()
        && ch.email.is_none()
    {
        return Err(ApiError::invalid("Nothing to change."));
    }
    let u = auth.user().to_owned();
    let t = target.clone();
    let new_email = ch.email.clone();
    let old_email = match &new_email {
        Some(_) => {
            let t2 = t.clone();
            st.read(&auth.org, move |s| s.get_user(&t2))
                .await
                .ok()
                .and_then(|u| u.email)
        }
        None => None,
    };
    let deactivate = ch.deactivated == Some(true);
    let c = st
        .commit(&auth.org, move |s| sql(s).change_member(&w, &u, &t, ch))
        .await?;
    if deactivate {
        st.people.presence.user_removed(&auth.org.org_id, &target);
        st.fanout
            .close_user(&auth.org.org_id, &target, protocol::CLOSE_TOKEN_REVOKED);
        close_bots_of(&st, &auth, &target, None).await;
    }
    if let Some(new) = new_email
        && mailer.enabled()
    {
        use crate::auth::tokens::{random_digits, sha256_hex};
        let code = random_digits(6);
        let h = sha256_hex(&format!("emailchange:{target}:{code}"));
        let expires = st.auth.now_us() + st.auth.cfg.verify_ttl_s * 1_000_000;
        let (t3, n3) = (target.clone(), new.clone());
        let stored = st
            .read(&auth.org, move |s| {
                sql(s).auth_tokens_delete_payload(&n3, "email_change")?;
                sql(s).auth_token_put(&h, "email_change", Some(&t3), &n3, expires)
            })
            .await
            .is_ok();
        let l = crate::lang::for_mail(&st, &auth.org, Some(&target), None).await;
        if stored {
            let _ = mailer.send_in(
                &auth.org.org_id,
                crate::auth::templates::email_change_code(l, &code).to(new),
            );
        }
        if let Some(old) = old_email {
            let _ = mailer.send_in(
                &auth.org.org_id,
                crate::auth::templates::email_change_notice(l).to(old),
            );
        }
    } else if let Some(old) = old_email {
        let l = crate::lang::for_mail(&st, &auth.org, Some(&target), None).await;
        let _ = mailer.send_in(
            &auth.org.org_id,
            crate::auth::templates::email_change_notice(l).to(old),
        );
    }
    Ok(Json(c.value))
}

/// Closes the sockets of the bots `owner` owns in workspace `ws` (every
/// workspace when `None`); they were retired with the owner.
async fn close_bots_of(st: &Arc<AppState>, auth: &Authed, owner: &str, ws: Option<&str>) {
    let (o, w) = (owner.to_owned(), ws.map(str::to_owned));
    if let Ok(bots) = st
        .read(&auth.org, move |s| sql(s).bots_owned_by(&o, w.as_deref()))
        .await
    {
        for b in bots {
            st.fanout
                .close_user(&auth.org.org_id, &b, protocol::CLOSE_TOKEN_REVOKED);
        }
    }
}

pub async fn remove_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let (w2, t2) = (w.clone(), target.clone());
    st.commit(&auth.org, move |s| {
        sql(s).remove_from_workspace(&w2, &u, &t2)
    })
    .await?;
    let key = WsKey {
        org: auth.org.org_id.clone(),
        ws: w.clone(),
    };
    st.fanout
        .close_user_in(&key, &target, protocol::CLOSE_TOKEN_REVOKED);
    close_bots_of(&st, &auth, &target, Some(&w)).await;
    // Removed from their last workspace: their sessions, tokens and sockets
    // ended with the write (`AppState::commit`).
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Transfer {
    user_id: String,
}

pub async fn transfer(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<Transfer>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).transfer_ownership(&w, &u, &req.user_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn overview(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let w2 = w.clone();
    let c = st
        .commit(&auth.org, move |s| sql(s).admin_overview(&w2, &u))
        .await?;
    let mut v = c.value;
    let usage = st.read(&auth.org, move |s| files_of(s)?.usage(&w)).await?;
    v["storage"] = serde_json::to_value(usage).unwrap_or(Value::Null);
    Ok(Json(v))
}

pub async fn leave(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let w2 = w.clone();
    st.commit(&auth.org, move |s| sql(s).leave_workspace(&w2, &u))
        .await?;
    let key = WsKey {
        org: auth.org.org_id.clone(),
        ws: w,
    };
    st.fanout
        .close_user_in(&key, auth.user(), protocol::CLOSE_TOKEN_REVOKED);
    let ws = key.ws.clone();
    close_bots_of(&st, &auth, auth.user(), Some(&ws)).await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- organisation

pub async fn org_workspaces(
    State(st): State<Arc<AppState>>,
    auth: Authed,
) -> ApiResult<Json<Value>> {
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_org_workspaces(&u))
        .await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub struct NewWorkspace {
    name: String,
}

pub async fn create_workspace(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<NewWorkspace>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).create_workspace_as(&u, admin, &req.name)
        })
        .await?;
    let (info, role) = c.value;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": info.id, "name": info.name, "icon_url": info.icon_url, "role": role })),
    ))
}

#[derive(Deserialize, Default)]
pub struct Reauth {
    password: Option<String>,
    code: Option<String>,
}

/// `DELETE /v1/admin/workspaces/{w}`: marks the workspace deleted at once
/// (everything of it is refused, its sockets close) and purges it after a grace
/// period. An organisation owner or the workspace's primary owner, who proves
/// who they are again; never the organisation's last workspace.
pub async fn delete_workspace(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<Reauth>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(e) = auth.require_write().and_then(|()| admin_scope(&auth)) {
        return e.into_response();
    }
    if let Err(r) =
        super::auth::require_reauth(&st, &auth, req.password.as_deref(), req.code.as_deref()).await
    {
        return r;
    }
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let c = match st
        .commit(&auth.org, move |s| sql(s).delete_workspace(&w2, Some(&u)))
        .await
    {
        Ok(c) => c,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let d = c.value;
    // The calls ended in the same commit; close their rooms on the media
    // server too (the built-in relay already followed the `call_ended` events).
    for call in &d.calls {
        st.features.media().end(&auth.org.org_id, call);
    }
    st.fanout.close_workspace(
        &WsKey {
            org: auth.org.org_id.clone(),
            ws: w.clone(),
        },
        protocol::CLOSE_TOKEN_REVOKED,
    );
    st.guests.end_workspace(&auth.org.org_id, &w);
    st.auth.log(
        "workspace_deleted",
        &[("workspace", &w), ("user", auth.user())],
    );
    Json(json!({ "id": w, "deleted_at": d.deleted_at, "purge_at": d.purge_at })).into_response()
}

/// `POST /v1/admin/workspaces/{w}/restore`: within the grace period, brings a
/// deleted workspace and its members back.
pub async fn restore_workspace(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (u, w2) = (auth.user().to_owned(), w.clone());
    st.commit(&auth.org, move |s| sql(s).restore_workspace(&w2, Some(&u)))
        .await?;
    st.auth.log(
        "workspace_restored",
        &[("workspace", &w), ("user", auth.user())],
    );
    let w2 = w.clone();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_org_workspaces_of(&w2))
        .await?;
    Ok(Json(rows))
}

pub async fn get_org(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            if !sql(s).is_org_owner(&u)? {
                return Err(crate::store::StoreError::Forbidden(
                    "only organisation owners may do that".into(),
                ));
            }
            sql(s).org_settings()
        })
        .await?,
    ))
}

pub async fn patch_org(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    RawJson(body): RawJson,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let enabling = body.get("require_two_factor").and_then(Value::as_bool) == Some(true);
    let c = st
        .commit(&auth.org, move |s| sql(s).patch_org_settings(&u, &body))
        .await?;
    if enabling {
        // Members without a second factor are held at enrolment from now on,
        // sockets they already have open included.
        let held = st
            .read(&auth.org, |s| sql(s).users_without_second_factor())
            .await?;
        for user in held {
            st.fanout
                .close_user(&auth.org.org_id, &user, protocol::CLOSE_TOKEN_REVOKED);
        }
    }
    Ok(Json(c.value))
}

#[derive(Deserialize)]
pub struct AcceptInvite {
    token: String,
}

/// A signed-in person joins another workspace of the organisation.
pub async fn accept_invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(req): Body<AcceptInvite>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let hash = sha256_hex(req.token.trim());
    let c = st
        .commit(&auth.org, move |s| sql(s).accept_invite_as(&u, &hash))
        .await?;
    let (info, role) = c.value;
    Ok(Json(
        json!({ "id": info.id, "name": info.name, "icon_url": info.icon_url, "role": role }),
    ))
}

/// Ends every browser session, device and token of a member without
/// deactivating the account.
pub async fn sign_out_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    let mut ids = st
        .commit(&auth.org, move |s| {
            sql(s).check_can_act_on(&w, &actor, &t)?;
            sql(s).web_sessions_delete_user(&t, None)?;
            let ids = sql(s).revoke_devices_of(&t, None)?;
            super::auth::with_revoked(s, &t, None, &actor, ids)
        })
        .await?
        .value;
    ids.dedup();
    super::auth::close_devices(&st, &auth.org.org_id, &ids);
    st.auth.log(
        "member_signed_out",
        &[("user", &target), ("by", auth.user())],
    );
    Ok(StatusCode::NO_CONTENT)
}

/// The member chooses a new password at their next sign-in.
pub async fn force_password_reset(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    // The member's sessions, devices and tokens end with it: they sign in
    // again and choose the new password.
    let mut ids = st
        .commit(&auth.org, move |s| {
            sql(s).force_password_reset(&w, &actor, &t)?;
            sql(s).web_sessions_delete_user(&t, None)?;
            let ids = sql(s).revoke_devices_of(&t, None)?;
            super::auth::with_revoked(s, &t, None, &actor, ids)
        })
        .await?
        .value;
    ids.dedup();
    super::auth::close_devices(&st, &auth.org.org_id, &ids);
    st.auth.log(
        "password_reset_forced",
        &[("user", &target), ("by", auth.user())],
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DeactivateSelf {
    password: String,
    #[serde(default)]
    code: String,
}

/// A person deactivates their own account: the password again (and a second
/// factor code when they have one), never with a personal access token.
/// Sessions, tokens and sockets end.
pub async fn deactivate_self(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(b): Body<DeactivateSelf>,
) -> Result<StatusCode, axum::response::Response> {
    use axum::response::IntoResponse;
    if auth
        .principal
        .device_id
        .starts_with(crate::auth::pat::ID_PREFIX)
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "A personal access token cannot deactivate the account.",
        )
        .into_response());
    }
    super::auth::require_password(&st, &auth, &b.password).await?;
    let (u, code, now) = (auth.user().to_owned(), b.code.clone(), st.auth.now_s());
    let second_ok = st
        .read(&auth.org, move |s| {
            if !sql(s).has_totp(&u)? {
                return Ok(true);
            }
            super::auth::check_second_factor(s, &u, &code, now)
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if !second_ok {
        return Err(ApiError::field("code", "That code is not right.")
            .status(StatusCode::FORBIDDEN)
            .into_response());
    }
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).deactivate_self(&u))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let u = auth.user().to_owned();
    let mut ids = st
        .commit(&auth.org, move |s| {
            sql(s).web_sessions_delete_user(&u, None)?;
            let ids = sql(s).revoke_devices_of(&u, None)?;
            super::auth::with_revoked(s, &u, None, &u, ids)
        })
        .await
        .map(|c| c.value)
        .map_err(|e| ApiError::from(e).into_response())?;
    ids.dedup();
    super::auth::close_devices(&st, &auth.org.org_id, &ids);
    st.people
        .presence
        .user_removed(&auth.org.org_id, auth.user());
    st.fanout
        .close_user(&auth.org.org_id, auth.user(), protocol::CLOSE_TOKEN_REVOKED);
    close_bots_of(&st, &auth, auth.user(), None).await;
    st.auth.log("self_deactivated", &[("user", auth.user())]);
    Ok(StatusCode::NO_CONTENT)
}

/// Ends every session, device, token and socket of an account.
async fn end_account_access(st: &Arc<AppState>, auth: &Authed, target: &str) -> ApiResult<()> {
    let (t, actor) = (target.to_owned(), auth.user().to_owned());
    let mut ids = st
        .commit(&auth.org, move |s| {
            sql(s).web_sessions_delete_user(&t, None)?;
            let ids = sql(s).revoke_devices_of(&t, None)?;
            super::auth::with_revoked(s, &t, None, &actor, ids)
        })
        .await?
        .value;
    ids.dedup();
    super::auth::close_devices(st, &auth.org.org_id, &ids);
    st.fanout
        .close_user(&auth.org.org_id, target, protocol::CLOSE_TOKEN_REVOKED);
    Ok(())
}

/// Closes the sockets of an account whose access a write ended.
fn close_ended(st: &Arc<AppState>, auth: &Authed, target: &str, ids: &[String]) {
    super::auth::close_devices(st, &auth.org.org_id, ids);
    st.fanout
        .close_user(&auth.org.org_id, target, protocol::CLOSE_TOKEN_REVOKED);
}

/// Tells the member by mail that an administrator removed their second factor.
async fn mail_second_factor_reset(st: &Arc<AppState>, auth: &Authed, target: &str) {
    let mailer = st.auth.mailer();
    if !mailer.enabled() {
        return;
    }
    let t = target.to_owned();
    if let Some(email) = st
        .read(&auth.org, move |s| s.get_user(&t))
        .await
        .ok()
        .and_then(|u| u.email)
    {
        let l = crate::lang::for_mail(st, &auth.org, Some(target), None).await;
        let _ = mailer.send_in(
            &auth.org.org_id,
            crate::auth::templates::second_factor_reset_notice(l).to(&email),
        );
    }
}

/// An admin removes a member's authenticator and passkeys (a lost device),
/// under the one account rule. Their sessions end and they are mailed.
pub async fn reset_second_factor(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    let ids = st
        .commit(&auth.org, move |s| {
            sql(s).reset_second_factor(Some(&w), &actor, &t)
        })
        .await?
        .value;
    // Their sessions, devices and tokens ended in the same write.
    close_ended(&st, &auth, &target, &ids);
    mail_second_factor_reset(&st, &auth, &target).await;
    st.auth.log(
        "second_factor_reset",
        &[("user", &target), ("by", auth.user())],
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct AccountsQuery {
    #[serde(default)]
    in_no_workspace: bool,
    limit: Option<usize>,
    cursor: Option<String>,
}

/// Organisation owners: the people in no workspace (nobody else can reach
/// them through a workspace route).
pub async fn list_accounts(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Q(q): Q<AccountsQuery>,
) -> ApiResult<Json<Value>> {
    admin_scope(&auth)?;
    if !q.in_no_workspace {
        return Err(ApiError::invalid(
            "Only the people in no workspace are listed: pass in_no_workspace=true.",
        ));
    }
    let u = auth.user().to_owned();
    let (limit, cursor) = (q.limit.unwrap_or(100), q.cursor);
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_accounts_in_no_workspace(&u, limit, cursor.as_deref())
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

/// Organisation owners: end every session, device and token of an account.
pub async fn account_sign_out(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(target): P<String>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    st.read(&auth.org, move |s| {
        sql(s).check_org_account_action(&actor, &t)
    })
    .await?;
    end_account_access(&st, &auth, &target).await?;
    st.auth.log(
        "member_signed_out",
        &[("user", &target), ("by", auth.user())],
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn account_deactivation(
    st: &Arc<AppState>,
    auth: &Authed,
    target: String,
    deactivated: bool,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    st.commit(&auth.org, move |s| {
        sql(s).set_account_deactivated(&actor, &t, deactivated)
    })
    .await?;
    if deactivated {
        end_account_access(st, auth, &target).await?;
        st.people.presence.user_removed(&auth.org.org_id, &target);
        close_bots_of(st, auth, &target, None).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn account_deactivate(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(target): P<String>,
) -> ApiResult<StatusCode> {
    account_deactivation(&st, &auth, target, true).await
}

pub async fn account_reactivate(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(target): P<String>,
) -> ApiResult<StatusCode> {
    account_deactivation(&st, &auth, target, false).await
}

/// Organisation owners: remove an account's second factor.
pub async fn account_reset_second_factor(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(target): P<String>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    admin_scope(&auth)?;
    let (actor, t) = (auth.user().to_owned(), target.clone());
    let ids = st
        .commit(&auth.org, move |s| {
            sql(s).reset_second_factor(None, &actor, &t)
        })
        .await?
        .value;
    // Their sessions, devices and tokens ended in the same write.
    close_ended(&st, &auth, &target, &ids);
    mail_second_factor_reset(&st, &auth, &target).await;
    st.auth.log(
        "second_factor_reset",
        &[("user", &target), ("by", auth.user())],
    );
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{delete, get, patch, post};
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/settings",
            get(get_settings).patch(patch_settings),
        )
        .route("/v1/workspaces/{w}/admin/members", get(members))
        .route("/v1/workspaces/{w}/admin/members.csv", get(members_csv))
        .route(
            "/v1/workspaces/{w}/admin/members/{u}",
            patch(patch_member).delete(remove_member),
        )
        .route(
            "/v1/workspaces/{w}/admin/members/{u}/sign-out",
            post(sign_out_member),
        )
        .route(
            "/v1/workspaces/{w}/admin/members/{u}/force-password-reset",
            post(force_password_reset),
        )
        .route(
            "/v1/workspaces/{w}/admin/members/{u}/reset-second-factor",
            post(reset_second_factor),
        )
        .route("/v1/admin/accounts", get(list_accounts))
        .route("/v1/admin/accounts/{u}/sign-out", post(account_sign_out))
        .route(
            "/v1/admin/accounts/{u}/deactivate",
            post(account_deactivate),
        )
        .route(
            "/v1/admin/accounts/{u}/reactivate",
            post(account_reactivate),
        )
        .route(
            "/v1/admin/accounts/{u}/reset-second-factor",
            post(account_reset_second_factor),
        )
        .route(
            "/v1/workspaces/{w}/admin/transfer-ownership",
            post(transfer),
        )
        .route("/v1/workspaces/{w}/admin/overview", get(overview))
        .route("/v1/workspaces/{w}/leave", post(leave))
        .route(
            "/v1/admin/workspaces",
            get(org_workspaces).post(create_workspace),
        )
        .route("/v1/admin/workspaces/{w}", delete(delete_workspace))
        .route("/v1/admin/workspaces/{w}/restore", post(restore_workspace))
        .route("/v1/admin/org", get(get_org).patch(patch_org))
        .route("/v1/me/deactivate", post(deactivate_self))
        .route("/v1/invites/accept", post(accept_invite))
}

#[cfg(test)]
mod csv_tests {
    use super::csv_cell;

    #[test]
    fn cells_that_start_like_a_formula_are_defused() {
        for lead in ["=", "+", "-", "@", "\t", "\r"] {
            let v = format!("{lead}cmd");
            assert!(csv_cell(&v).trim_matches('"').starts_with('\''), "{v:?}");
        }
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a=b"), "a=b");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=1,2"), "\"'=1,2\"");
    }
}
