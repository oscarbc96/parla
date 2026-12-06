//! Search endpoints (protocol 9.3).

use std::sync::Arc;

use axum::Json;
use axum::extract::{RawQuery, State};
use parla_protocol::{Conversation, FileHit, MessageHit, Page, SearchQuery, SearchSort};
use serde::Deserialize;

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, P};
use crate::state::AppState;
use crate::store::search_of;

fn parse(raw: Option<String>) -> ApiResult<SearchQuery> {
    let pairs: Vec<(String, String)> = serde_urlencoded::from_str(raw.as_deref().unwrap_or(""))
        .map_err(|_| ApiError::invalid("Invalid query string."))?;
    let mut q = SearchQuery::default();
    let num = |k: &str, v: &str| {
        v.parse::<u64>()
            .map_err(|_| ApiError::field(k, format!("{k} must be a number.")))
    };
    for (k, v) in pairs {
        match k.as_str() {
            "q" => q.q = Some(v),
            "in" => q.in_.push(v),
            "from" => q.from.push(v),
            "before" => q.before = Some(num("before", &v)?),
            "after" => q.after = Some(num("after", &v)?),
            "has" => q.has.push(v),
            "is" => q.is.push(v),
            "with" => q.with.push(v),
            "to" => q.to.push(v),
            "reaction" => q.reaction.push(v),
            "mentions" => q.mentions.push(v),
            "type" => q.file_type.push(v),
            "sort" => {
                q.sort = Some(match v.as_str() {
                    "relevance" => SearchSort::Relevance,
                    "newest" => SearchSort::Newest,
                    _ => return Err(ApiError::field("sort", "sort is relevance or newest.")),
                })
            }
            "limit" => q.limit = Some(num("limit", &v)?.min(u64::from(u32::MAX)) as u32),
            "cursor" => q.cursor = Some(v),
            _ => {}
        }
    }
    Ok(q)
}

pub async fn messages(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Page<MessageHit>>> {
    let q = parse(raw)?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            search_of(s)?.search_messages(&w, &u, &q)
        })
        .await?,
    ))
}

pub async fn files(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Page<FileHit>>> {
    let q = parse(raw)?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| search_of(s)?.search_files(&w, &u, &q))
            .await?,
    ))
}

#[derive(Deserialize, Default)]
struct ConvParams {
    q: Option<String>,
    limit: Option<u32>,
}

pub async fn conversations(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Page<Conversation>>> {
    let p: ConvParams = serde_urlencoded::from_str(raw.as_deref().unwrap_or(""))
        .map_err(|_| ApiError::invalid("Invalid query string."))?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| {
            search_of(s)?.search_conversations(&w, &u, p.q.as_deref().unwrap_or(""), p.limit)
        })
        .await?;
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}
