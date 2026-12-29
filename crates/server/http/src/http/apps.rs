//! Apps beyond messages: link domains and link unfurling (protocol 9.9.6),
//! and messages an app sends to one person on its own (9.9.7).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::routing::{get, post};
use protocol::Content;
use serde::Deserialize;
use serde_json::{Value, json};

use super::commands::{push, take};
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P};
use crate::blob::read_bounded;
use crate::state::AppState;
use crate::store::{AppCard, MAX_APP_LINKS, files_of, sql};

// ---------------------------------------------------------------- link domains

#[derive(Deserialize)]
pub struct Domains {
    #[serde(default)]
    domains: Vec<String>,
}

pub async fn domains_set(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot)): P<(String, String)>,
    Body(req): Body<Domains>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "link-domains", auth.user(), 10, 0.2)?;
    let u = auth.user().to_owned();
    // Approving is administration: without the scope the list waits.
    let admin = auth.has_scope("admin");
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).set_link_domains(&w, &u, admin, &bot, &req.domains)
        })
        .await?;
    Ok(Json(json!({ "items": r.value })))
}

pub async fn domains_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| {
            sql(s).list_link_domains(&w, &u, admin, Some(&bot))
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn domains_all(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| {
            sql(s).list_link_domains(&w, &u, admin, None)
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn domain_approve(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, domain)): P<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).approve_link_domain(&w, &u, &bot, &domain)
        })
        .await?;
    Ok(Json(json!({ "items": r.value })))
}

// ---------------------------------------------------------------- unfurling

#[derive(Deserialize)]
pub struct Link {
    url: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    image_url: Option<String>,
    #[serde(default)]
    image_file: Option<String>,
}

#[derive(Deserialize)]
pub struct Unfurl {
    #[serde(default)]
    links: Vec<Link>,
}

/// The server URL of the stored image a link names, or `None` without one.
async fn image_of(st: &AppState, auth: &Authed, w: &str, link: &Link) -> ApiResult<Option<String>> {
    let blobs_unavailable = || ApiError::field("image_url", "Images are not available.");
    let bad_image = |f: &'static str| ApiError::field(f, "The image could not be used.");
    match (&link.image_url, &link.image_file) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(ApiError::field(
            "image_url",
            "Name an image by address or by file, not both.",
        )),
        (Some(url), None) => {
            if !st.previews.enabled() {
                return Err(blobs_unavailable());
            }
            let sha = st
                .previews
                .fetch_image(&auth.org, url)
                .await
                .ok_or_else(|| bad_image("image_url"))?;
            Ok(Some(st.previews.image_url(w, &sha)))
        }
        (None, Some(file)) => {
            if !st.previews.enabled() {
                return Err(blobs_unavailable());
            }
            let (w2, u2, f2) = (w.to_owned(), auth.user().to_owned(), file.clone());
            let blob = st
                .read(&auth.org, move |s| files_of(s)?.file_blob(&w2, &u2, &f2))
                .await?;
            if !blob.mime.starts_with("image/")
                || blob.size as usize > st.previews.max_image_bytes()
            {
                return Err(bad_image("image_file"));
            }
            let blobs = st.read(&auth.org, |s| files_of(s)?.blobs()).await?;
            let bytes = read_bounded(&*blobs, &blob.sha256, st.previews.max_image_bytes() as u64)
                .await
                .map_err(|_| bad_image("image_file"))?;
            let sha = st
                .previews
                .ingest_image(&auth.org, bytes)
                .await
                .ok_or_else(|| bad_image("image_file"))?;
            Ok(Some(st.previews.image_url(w, &sha)))
        }
    }
}

pub async fn unfurl(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    Body(req): Body<Unfurl>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "unfurl", auth.user(), 20, 2.0)?;
    if req.links.is_empty() || req.links.len() > MAX_APP_LINKS {
        return Err(ApiError::field("links", "Send 1 to 5 links."));
    }
    // Before any image is fetched: the app must be allowed to do this at all.
    let (w2, u2, c2) = (w.clone(), auth.user().to_owned(), c.clone());
    let urls: Vec<String> = req.links.iter().map(|l| l.url.clone()).collect();
    st.read(&auth.org, move |s| {
        sql(s).check_unfurl(&w2, &u2, &c2, ts, &urls)
    })
    .await?;
    let mut cards = Vec::with_capacity(req.links.len());
    for l in &req.links {
        cards.push(AppCard {
            url: l.url.clone(),
            title: l.title.clone(),
            text: l.text.clone(),
            image_url: image_of(&st, &auth, &w, l).await?,
        });
    }
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).unfurl_links(&w, &u, &c, ts, &cards)
        })
        .await?;
    Ok(Json(json!({ "ok": true, "links": r.value })))
}

// ---------------------------------------------------------------- ephemeral messages

#[derive(Deserialize)]
pub struct Ephemeral {
    user: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    content: Option<Content>,
    #[serde(default)]
    thread_root: Option<u64>,
}

pub async fn ephemeral(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<Ephemeral>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    // Per app and per person, so one app cannot flood a person.
    take(&st, &auth.org.org_id, "ephemeral-app", auth.user(), 30, 1.0)?;
    let (w2, bot, c2, user) = (
        w.clone(),
        auth.user().to_owned(),
        c.clone(),
        req.user.clone(),
    );
    let (content, text) = st
        .read(&auth.org, move |s| {
            sql(s).check_app_ephemeral(
                &w2,
                &bot,
                &c2,
                &user,
                req.thread_root,
                req.text,
                req.content,
            )
        })
        .await?;
    // Only what would be shown counts against the person's bucket.
    take(
        &st,
        &auth.org.org_id,
        "ephemeral-user",
        &format!("{}:{}", auth.user(), req.user),
        5,
        0.2,
    )?;
    push(
        &st,
        &auth.org.org_id,
        &w,
        &req.user,
        json!({
            "type": "ephemeral_message", "conversation": c,
            "thread_root": req.thread_root, "bot": auth.user(), "text": text, "content": content,
        }),
    );
    Ok(Json(json!({ "ok": true })))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/link-domains", get(domains_all))
        .route(
            "/v1/workspaces/{w}/bots/{id}/link-domains",
            get(domains_list).put(domains_set),
        )
        .route(
            "/v1/workspaces/{w}/bots/{id}/link-domains/{domain}/approve",
            post(domain_approve),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/unfurl",
            post(unfurl),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/ephemeral",
            post(ephemeral),
        )
}
