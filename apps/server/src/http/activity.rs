//! Activity and account notification settings (protocol 9.60.1, 9.60.2).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::state::AppState;
use crate::store::{StoreError, sql};

#[derive(Deserialize, Default)]
pub struct ListParams {
    types: Option<String>,
    unread: Option<bool>,
    cursor: Option<String>,
    limit: Option<u32>,
}

fn split(t: Option<&str>) -> Vec<String> {
    t.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListParams>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let types = split(q.types.as_deref());
    let v = st
        .read(&auth.org, move |s| {
            sql(s).activity(
                &w,
                &u,
                &types,
                q.unread.unwrap_or(false),
                q.cursor.as_deref(),
                q.limit,
            )
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
pub struct MarkBody {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    all: bool,
    types: Option<String>,
}

pub async fn mark(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(b): Body<MarkBody>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    if !b.all && b.ids.is_empty() {
        return Err(ApiError::invalid("Name ids or set all."));
    }
    let u = auth.user().to_owned();
    let types = split(b.types.as_deref());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).mark_activity(&w, &u, &b.ids, b.all, &types)
        })
        .await?;
    Ok(Json(json!({ "unread": r.value })))
}

async fn first_ws(st: &AppState, auth: &Authed) -> ApiResult<String> {
    let u = auth.user().to_owned();
    let ws = st
        .read(&auth.org, move |s| {
            for w in s.list_workspaces()? {
                if s.workspace_role(&w.id, &u)?.is_some() {
                    return Ok(w.id);
                }
            }
            Err(StoreError::NotFound("workspace".into()))
        })
        .await?;
    Ok(ws)
}

pub async fn get_settings(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let ws = first_ws(&st, &auth).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).notification_settings(&ws, &u))
            .await?,
    ))
}

pub async fn put_settings(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(b): Body<Value>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let ws = first_ws(&st, &auth).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).put_notification_settings(&ws, &u, &b)
        })
        .await?;
    Ok(Json(r.value))
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

#[derive(Deserialize)]
pub struct ChangeEmail {
    email: String,
    password: Option<String>,
    code: Option<String>,
}

/// `POST /v1/me/email`: a member asks to change their own address. The person
/// proves who they are again (password, second factor or a recent sign-in), a
/// code goes to the new address and the old one is told; the address changes
/// when the code comes back to `POST /v1/me/email/confirm`.
pub async fn change_email(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(b): Body<ChangeEmail>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match change_email_inner(&st, &auth, b).await {
        Ok(()) => axum::http::StatusCode::NO_CONTENT.into_response(),
        Err(r) => r,
    }
}

async fn change_email_inner(
    st: &Arc<AppState>,
    auth: &Authed,
    b: ChangeEmail,
) -> Result<(), axum::response::Response> {
    use crate::auth::tokens::{random_digits, sha256_hex};
    use axum::response::IntoResponse;
    let fail = |e: ApiError| e.into_response();
    auth.require_write().map_err(fail)?;
    let mailer = st.auth.mailer();
    if !mailer.enabled() {
        return Err(fail(ApiError::invalid(
            "Changing an address needs the server to send mail (to confirm it).",
        )));
    }
    let new = b.email.trim().to_lowercase();
    if !super::auth::valid_email(&new) {
        return Err(fail(ApiError::field(
            "email",
            "That email address is not valid.",
        )));
    }
    let u = auth.user().to_owned();
    let u2 = u.clone();
    st.read(&auth.org, move |s| {
        sql(s).check_profile_lock(&u2, "members_edit_email")
    })
    .await
    .map_err(|e| fail(e.into()))?;
    super::auth::require_reauth(st, auth, b.password.as_deref(), b.code.as_deref()).await?;
    let (u2, n2) = (u.clone(), new.clone());
    let old = st
        .commit(&auth.org, move |s| sql(s).request_email_change(&u2, &n2))
        .await
        .map_err(|e| fail(e.into()))?
        .value;
    let code = random_digits(6);
    let h = sha256_hex(&format!("emailchange:{u}:{code}"));
    let expires = st.auth.now_us() + st.auth.cfg.verify_ttl_s * 1_000_000;
    let (u3, n3) = (u.clone(), new.clone());
    let stored = st
        .read(&auth.org, move |s| {
            sql(s).auth_tokens_delete_payload(&n3, "email_change")?;
            sql(s).auth_token_put(&h, "email_change", Some(&u3), &n3, expires)
        })
        .await
        .is_ok();
    let l = crate::lang::for_mail(st, &auth.org, Some(&u), None).await;
    if stored {
        let _ = mailer.send_in(
            &auth.org.org_id,
            crate::auth::templates::email_change_self_code(l, &code).to(new),
        );
    }
    if let Some(old) = old {
        let _ = mailer.send_in(
            &auth.org.org_id,
            crate::auth::templates::email_change_notice(l).to(old),
        );
    }
    Ok(())
}

/// `POST /v1/me/email/confirm`: proves the address an administrator set.
pub async fn confirm_email(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(b): Body<CodeBody>,
) -> ApiResult<axum::http::StatusCode> {
    use crate::auth::tokens::sha256_hex;
    let u = auth.user().to_owned();
    let key = format!("acct:emailchange:{u}");
    if st.auth.in_org(&auth.org).throttle_fails(&key).await >= 5 {
        return Err(ApiError::invalid("Too many attempts.")
            .status(axum::http::StatusCode::TOO_MANY_REQUESTS));
    }
    let h = sha256_hex(&format!("emailchange:{u}:{}", b.code.trim()));
    let u2 = u.clone();
    let taken = st
        .read(&auth.org, move |s| {
            sql(s).auth_token_take(&h, "email_change")
        })
        .await?;
    let Some((_, new)) = taken else {
        super::auth::fail_account(&st, &auth.org, &key).await;
        return Err(ApiError::invalid("That code is not right or has expired."));
    };
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    st.commit(&auth.org, move |s| sql(s).confirm_email_change(&u2, &new))
        .await?;
    // A new address ends what the old one could still do: outstanding reset
    // links and sign-in codes go, and every other session is signed out.
    let (u3, dev) = (u.clone(), auth.principal.device_id.clone());
    let ended = st
        .commit(&auth.org, move |s| {
            sql(s).auth_tokens_delete_user(&u3, "reset")?;
            sql(s).auth_tokens_delete_user(&u3, "signin_code")?;
            let ids = sql(s).revoke_devices_of(&u3, Some(&dev))?;
            // Personal access tokens and the apps acting for the member lose
            // their access with the old address; the current device stays.
            super::auth::with_revoked(s, &u3, Some(&dev), &u3, ids)
        })
        .await?
        .value;
    super::auth::close_devices(&st, &auth.org.org_id, &ended);
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/activity", get(list))
        .route("/v1/workspaces/{w}/activity/read", post(mark))
        .route(
            "/v1/me/notification-settings",
            get(get_settings).put(put_settings),
        )
        .route("/v1/me/email", post(change_email))
        .route("/v1/me/email/confirm", post(confirm_email))
}
