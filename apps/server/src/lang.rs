//! Page and mail languages. The catalogue, parsing and lookup live in
//! `parla_server_base::lang` (re-exported here so `crate::lang::X` paths are
//! unchanged); the parts that read the organisation default stay here.

pub use parla_server_base::lang::*;

/// The language to mail a person: their own preference (by user id, else by
/// address), else the organisation default, else English.
pub async fn for_mail(
    st: &crate::state::AppState,
    org: &parla_server_ext::OrgContext<dyn crate::store::Storage>,
    user: Option<&str>,
    email: Option<&str>,
) -> Lang {
    let (u, e) = (user.map(str::to_owned), email.map(str::to_owned));
    st.read(org, move |s| {
        crate::store::sql(s).mail_language(u.as_deref(), e.as_deref())
    })
    .await
    .unwrap_or_default()
}

/// Middleware of the HTML pages: resolves the language of the request once
/// and renders the whole request in it (`current`).
pub async fn layer(
    axum::extract::State(st): axum::extract::State<std::sync::Arc<crate::state::AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (parts, body) = req.into_parts();
    let asked = parts
        .headers
        .get(axum::http::header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_accept_language);
    let l = match (asked, crate::http::resolve_org(&st, &parts)) {
        (Some(l), _) => l,
        (None, Ok(org)) => for_request(&st, &org, &parts.headers).await,
        (None, Err(_)) => Lang::default(),
    };
    let req = axum::extract::Request::from_parts(parts, body);
    scope(l, asked.is_some(), next.run(req)).await
}

/// The page language of a request: `Accept-Language`, else the organisation
/// default, else English.
pub async fn for_request(
    st: &crate::state::AppState,
    org: &parla_server_ext::OrgContext<dyn crate::store::Storage>,
    headers: &axum::http::HeaderMap,
) -> Lang {
    let asked = headers
        .get(axum::http::header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_accept_language);
    if let Some(l) = asked {
        return l;
    }
    st.read(org, |s| crate::store::sql(s).org_default_language())
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}
