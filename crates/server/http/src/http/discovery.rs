//! Discovery, session and bootstrap (protocol 3, 5.4, 7.2).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use protocol::{
    AuthInfo, Bootstrap, Discovery, OrganisationInfo, ProtocolVersions, ServerInfo, Session,
    SessionUser, SessionWorkspace, WebInfo,
};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, OrgOnly, P};
use crate::state::AppState;

pub async fn discovery(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
) -> ApiResult<Response> {
    let info = st.read(&org, |s| s.get_org()).await?;
    let mut auth = st.tokens.describe();
    for m in st.seams.authenticator.methods() {
        if !auth.methods.contains(&m) {
            auth.methods.push(m);
        }
    }
    if super::pages::email_code_offered(&st, &org).await
        && !auth.methods.iter().any(|m| m == "email_code")
    {
        auth.methods.push("email_code".to_owned());
    }
    for m in st.seams.offered_redirects(&org.org_id) {
        auth.methods.push(m.name().to_owned());
    }
    // Passkeys need a secure context: https, or a loopback address.
    let url = st.public_url(&org.org_id);
    if crate::auth::passkey::allowed_for_url(&url) && !auth.methods.iter().any(|m| m == "passkey") {
        auth.methods.push("passkey".to_owned());
    }
    let web = crate::web_client::available(&st);
    let d = Discovery {
        protocol: ProtocolVersions {
            versions: vec![1],
            preferred: 1,
        },
        server: ServerInfo {
            name: "Parla Server".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        organisation: OrganisationInfo {
            id: info.id,
            name: info.name,
            icon_url: None,
        },
        api_url: url.clone(),
        events_url: crate::config::events_url_of(&url),
        web_url: web.map(|_| format!("{url}/app/")),
        web: web.map(|c| WebInfo {
            version: c.version().map(str::to_owned),
        }),
        permalink: Some(format!("{url}/m/{{uuid}}")),
        auth: AuthInfo {
            issuer: url,
            client_id: "parla-desktop".into(),
            web_client_id: Some(st.auth.cfg.web_client_id.clone()),
            methods: auth.methods,
            dev_tokens: auth.dev_tokens,
        },
        capabilities: st.capabilities(),
        limits: st.config.limits.clone(),
        extensions: st.extension_infos(&org.org_id),
    };
    let mut r = Json(d).into_response();
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("max-age=300"),
    );
    Ok(r)
}

pub async fn session(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Session>> {
    let user_id = auth.user().to_owned();
    let uid = user_id.clone();
    // A user token sees the workspace it was granted in and no other.
    let only: Option<String> = auth.is_user_token().then(|| {
        auth.principal
            .scope
            .split_whitespace()
            .find_map(|s| s.strip_prefix("ws:"))
            .unwrap_or_default()
            .to_owned()
    });
    let (user, workspaces) = st
        .read(&auth.org, move |s| {
            let user = s.get_user(&uid)?;
            let mut out = vec![];
            for w in s.list_workspaces()? {
                if only.as_deref().is_some_and(|o| o != w.id) {
                    continue;
                }
                if let Some(role) = s.workspace_role(&w.id, &uid)? {
                    out.push(SessionWorkspace {
                        id: w.id,
                        name: w.name,
                        icon_url: w.icon_url,
                        role,
                    });
                }
            }
            Ok((user, out))
        })
        .await?;
    Ok(Json(Session {
        user: SessionUser {
            id: user.id,
            handle: user.handle,
            display_name: user.display_name,
        },
        device_id: auth.principal.device_id.clone(),
        scope: auth.principal.scope.clone(),
        workspaces,
    }))
}

/// The caller's role in `ws`: `404` for an unknown workspace, `403
/// not_member` when it exists but the caller is not in it.
pub async fn workspace_role(st: &AppState, auth: &Authed, ws: &str) -> ApiResult<String> {
    let (w, u) = (ws.to_owned(), auth.user().to_owned());
    let found = st
        .read(&auth.org, move |s| {
            let known = s.list_workspaces()?.iter().any(|x| x.id == w);
            let role = s.workspace_role(&w, &u)?;
            Ok((known, role))
        })
        .await?;
    match found {
        (_, Some(role)) => Ok(role),
        (_, None) => Err(ApiError::not_found("workspace")),
    }
}

pub async fn bootstrap(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Bootstrap>> {
    let admin = auth.has_scope("admin");
    let role = workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let mut b = st.read(&auth.org, move |s| s.bootstrap(&w, &u)).await?;
    b.capabilities = st.capabilities();
    {
        let (w3, u3) = (b.workspace.id.clone(), auth.user().to_owned());
        let links = st
            .read(&auth.org, move |s| {
                crate::store::sql(s).public_links_allowed(&w3, &u3)
            })
            .await?;
        if links {
            b.capabilities.push(protocol::caps::PUBLIC_LINKS.to_owned());
        }
    }
    let (w, u) = (b.workspace.id.clone(), auth.user().to_owned());
    let (w2, u2) = (w.clone(), u.clone());
    let mut policies = st
        .read(&auth.org, move |s| {
            crate::store::sql(s).policies_of(&w, &u, admin)
        })
        .await?;
    if !admin && !auth.is_session() {
        crate::store::narrow_token_policies(&mut policies);
    }
    b.policies = st.adjust_policies(&auth.org.org_id, &w2, &u2, &role, policies);
    let u = auth.user().to_owned();
    b.prefs.dnd = Some(
        st.read(&auth.org, move |s| crate::store::sql(s).dnd(&u))
            .await?,
    );
    b.prefs
        .extra
        .extend(super::drafts::bootstrap_extra(&st, &auth, &b.workspace.id).await?);
    Ok(Json(b))
}
