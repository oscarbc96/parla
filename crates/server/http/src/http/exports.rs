//! Export jobs: an organisation owner starts an export of the
//! organisation, any member one of their own data. The archive is built by
//! the job scheduler; the requester then asks for a short-lived, single-use
//! download link. See `docs/server/archive-format.md`.

use std::sync::Arc;

use crate::store::db::{OptionalExtension, params};
use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use parla_server_ext::{Actor, Outcome};
use protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, P, RawJson, SourceIp, resolve_org};
use crate::archive::{ExportOptions, job};
use crate::auth::tokens::{random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{export_action, new_id, sql};

/// How long a download link lives.
pub const LINK_TTL_US: u64 = 10 * 60 * 1_000_000;
const DAY_US: u64 = 24 * 3_600_000_000;
const ADMIN_PER_DAY: i64 = 10;
const MEMBER_PER_DAY: i64 = 1;
const WORKSPACE_PER_DAY: i64 = 3;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/admin/exports", post(admin_start).get(admin_list))
        .route("/v1/admin/exports/{id}", get(admin_get))
        .route("/v1/admin/exports/{id}/link", post(admin_link))
        .route(
            "/v1/workspaces/{w}/exports",
            post(workspace_start).get(workspace_list),
        )
        .route(
            "/v1/workspaces/{w}/export-schedules",
            post(schedule_create).get(schedule_list),
        )
        .route(
            "/v1/workspaces/{w}/export-schedules/{id}",
            axum::routing::patch(schedule_patch).delete(schedule_delete),
        )
        .route("/v1/workspaces/{w}/exports/{id}", get(workspace_get))
        .route("/v1/workspaces/{w}/exports/{id}/link", post(workspace_link))
        .route("/v1/me/export", post(member_start))
        .route("/v1/me/exports", get(member_list))
        .route("/v1/me/exports/{id}", get(member_get))
        .route("/v1/me/exports/{id}/link", post(member_link))
        .route("/v1/exports/download/{secret}", get(download))
}

#[derive(Deserialize, Default)]
struct StartBody {
    workspace: Option<String>,
    since: Option<Value>,
    #[serde(default)]
    no_files: bool,
}

async fn require_owner(st: &AppState, auth: &Authed) -> ApiResult<()> {
    if !auth.has_scope("admin") {
        return Err(ApiError::needs_admin_scope());
    }
    let u = auth.user().to_owned();
    let user = st.read(&auth.org, move |s| s.get_user(&u)).await?;
    if user.org_role == "owner" {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only an organisation owner can export the organisation.",
        ))
    }
}

async fn start(
    st: &Arc<AppState>,
    auth: &Authed,
    scope: &str,
    body: Value,
    ip: Option<std::net::IpAddr>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let b: StartBody = serde_json::from_value(if body.is_null() { json!({}) } else { body })
        .map_err(|e| ApiError::invalid(format!("Bad export request: {e}")))?;
    let since = match &b.since {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(
            n.as_u64()
                .ok_or_else(|| ApiError::field("since", "Must be microseconds."))?,
        ),
        Some(Value::String(s)) => {
            Some(crate::archive::parse_since(s).map_err(|e| ApiError::field("since", e))?)
        }
        Some(_) => {
            return Err(ApiError::field(
                "since",
                "Must be microseconds or an RFC 3339 time.",
            ));
        }
    };
    let user = auth.user().to_owned();
    let scope = scope.to_owned();
    let opts = if scope == "member" {
        ExportOptions {
            user: Some(user.clone()),
            no_files: b.no_files,
            since,
            workspace: None,
            public_only: false,
        }
    } else if let Some(w) = scope.strip_prefix("workspace:") {
        // The workspace's public data only: no private channel, no direct
        // message, no organisation settings.
        ExportOptions {
            workspace: Some(w.to_owned()),
            since,
            no_files: b.no_files,
            user: None,
            public_only: true,
        }
    } else {
        ExportOptions {
            workspace: b.workspace,
            since,
            no_files: b.no_files,
            user: None,
            public_only: false,
        }
    };
    let now = st.clock.now_us();
    let (id, u2) = (new_id("x_"), user.clone());
    let opts_json = serde_json::to_string(&opts).unwrap_or_default();
    let per_day = if scope == "member" {
        MEMBER_PER_DAY
    } else if scope.starts_with("workspace:") {
        WORKSPACE_PER_DAY
    } else {
        ADMIN_PER_DAY
    };
    let id2 = id.clone();
    let scope_row = scope.clone();
    let mut record = export_action("export.requested", Actor::User(user), &id, &scope, None);
    record.source_ip = ip;
    let outcome = st
        .commit(&auth.org, move |s| {
            sql(s).write(|t| {
                let active: i64 = t.conn.query_row(
                    "SELECT count(*) FROM export_jobs WHERE requester = ?1 AND state IN ('queued','running')",
                    [&u2],
                    |r| r.get(0),
                )?;
                if active > 0 {
                    return Ok(Err("active"));
                }
                let recent: i64 = t.conn.query_row(
                    "SELECT count(*) FROM export_jobs WHERE requester = ?1 AND scope = ?2 AND created > ?3",
                    params![u2, scope_row, now.saturating_sub(DAY_US) as i64],
                    |r| r.get(0),
                )?;
                if recent >= per_day {
                    return Ok(Err("rate"));
                }
                t.conn.execute(
                    "INSERT INTO export_jobs (id, requester, scope, options_json, state, created) VALUES (?1, ?2, ?3, ?4, 'queued', ?5)",
                    params![id2, u2, scope_row, opts_json, now as i64],
                )?;
                t.record_export(record)?;
                Ok(Ok(()))
            })
        })
        .await?
        .value;
    match outcome {
        Err("active") => {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "An export of yours is still running.",
            ));
        }
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::RateLimited,
                "Exports are limited; try again later.",
            )
            .with_detail(json!({ "retry_after_s": DAY_US / 1_000_000 })));
        }
        Ok(()) => {}
    }
    let payload = json!({ "id": id });
    let dedupe = format!("export:{id}");
    crate::store::blocking(&auth.org.storage, move |s| {
        sql(s)
            .enqueue_job(job::KIND, now, &payload, Some(&dedupe))
            .map(|_| ())
    })
    .await?;
    st.jobs
        .wake_kind(&auth.org.org_id, crate::archive::job::KIND);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "id": id, "state": "queued", "scope": scope })),
    ))
}

fn row_json(r: &crate::store::db::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "scope": r.get::<_, String>(1)?, "state": r.get::<_, String>(2)?,
        "created": r.get::<_, i64>(3)?, "finished": r.get::<_, Option<i64>>(4)?,
        "size": r.get::<_, Option<i64>>(5)?, "error": r.get::<_, Option<String>>(6)?,
        "schedule": r.get::<_, Option<String>>(7)?,
    }))
}

const COLS: &str = "id, scope, state, created, finished, size, error, schedule";

async fn list(st: &AppState, auth: &Authed, scope: &str) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let scope = scope.to_owned();
    let rows = st
        .read(&auth.org, move |s| {
            sql(s).read(|c| {
                let mut q = c.prepare(&format!(
                    "SELECT {COLS} FROM export_jobs WHERE requester = ?1 AND scope = ?2 ORDER BY created DESC LIMIT 50"
                ))?;
                Ok(q.query_map(params![u, scope], row_json)?.collect::<Result<Vec<_>, _>>()?)
            })
        })
        .await?;
    Ok(Json(json!({ "exports": rows })))
}

async fn get_one(st: &AppState, auth: &Authed, scope: &str, id: String) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let scope = scope.to_owned();
    let row = st
        .read(&auth.org, move |s| {
            sql(s).read(|c| {
                Ok(c.query_row(
                    &format!("SELECT {COLS} FROM export_jobs WHERE id = ?1 AND requester = ?2 AND scope = ?3"),
                    params![id, u, scope],
                    row_json,
                )
                .optional()?)
            })
        })
        .await?;
    row.map(Json).ok_or_else(|| ApiError::not_found("export"))
}

async fn link(
    st: &Arc<AppState>,
    auth: &Authed,
    scope: &str,
    id: String,
    ip: Option<std::net::IpAddr>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let secret = random_token(32);
    let hash = sha256_hex(&secret);
    let now = st.clock.now_us();
    let expires = now + LINK_TTL_US;
    let u = auth.user().to_owned();
    let scope = scope.to_owned();
    let mut record = export_action("export.linked", Actor::User(u.clone()), &id, &scope, None);
    record.source_ip = ip;
    let found = st
        .commit(&auth.org, move |s| {
            sql(s).write(|t| {
                let row: Option<Option<String>> = t
                    .conn
                    .query_row(
                        "UPDATE export_jobs SET link_hash = ?4, link_expires = ?5
                         WHERE id = ?1 AND requester = ?2 AND scope = ?3 AND state = 'done'
                         RETURNING schedule",
                        params![id, u, scope, hash, expires as i64],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(schedule) = row else {
                    return Ok(false);
                };
                if let Some(schedule) = schedule {
                    record.ids.insert("schedule".into(), schedule);
                }
                t.record_export(record)?;
                Ok(true)
            })
        })
        .await?
        .value;
    if !found {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "No finished export with that id.",
        ));
    }
    let url = format!(
        "{}/v1/exports/download/{secret}",
        st.public_url(&auth.org.org_id)
    );
    Ok(Json(
        json!({ "url": url, "expires_at": expires, "single_use": true }),
    ))
}

async fn admin_start(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    SourceIp(ip): SourceIp,
    RawJson(b): RawJson,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_owner(&st, &auth).await?;
    start(&st, &auth, "admin", b, ip).await
}
async fn admin_list(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    require_owner(&st, &auth).await?;
    list(&st, &auth, "admin").await
}
async fn admin_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
) -> ApiResult<Json<Value>> {
    require_owner(&st, &auth).await?;
    get_one(&st, &auth, "admin", id).await
}
async fn admin_link(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
    SourceIp(ip): SourceIp,
) -> ApiResult<Json<Value>> {
    require_owner(&st, &auth).await?;
    link(&st, &auth, "admin", id, ip).await
}
/// A workspace owner or admin (with an admin-scoped token): the workspace's
/// public data only. Private conversations and direct messages stay with the
/// organisation owner's full export.
async fn require_workspace_admin(st: &AppState, auth: &Authed, w: &str) -> ApiResult<String> {
    if !auth.has_scope("admin") {
        return Err(ApiError::needs_admin_scope());
    }
    let role = super::discovery::workspace_role(st, auth, w).await?;
    if crate::store::is_admin(&role) {
        Ok(format!("workspace:{w}"))
    } else {
        Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only a workspace owner or admin can export the workspace.",
        ))
    }
}
async fn workspace_start(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    SourceIp(ip): SourceIp,
    RawJson(b): RawJson,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let scope = require_workspace_admin(&st, &auth, &w).await?;
    start(&st, &auth, &scope, b, ip).await
}
async fn workspace_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let scope = require_workspace_admin(&st, &auth, &w).await?;
    list(&st, &auth, &scope).await
}
async fn workspace_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let scope = require_workspace_admin(&st, &auth, &w).await?;
    get_one(&st, &auth, &scope, id).await
}
async fn workspace_link(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    SourceIp(ip): SourceIp,
) -> ApiResult<Json<Value>> {
    let scope = require_workspace_admin(&st, &auth, &w).await?;
    link(&st, &auth, &scope, id, ip).await
}
#[derive(Deserialize)]
struct ScheduleBody {
    frequency: String,
    #[serde(default)]
    no_files: bool,
    keep: Option<u32>,
}

/// `POST /workspaces/{w}/export-schedules`: the workspace export recurs.
async fn schedule_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    super::extract::Json(b): super::extract::Json<ScheduleBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_workspace_admin(&st, &auth, &w).await?;
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).create_export_schedule(&w, &u, &b.frequency, b.no_files, b.keep)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(c.value)))
}

async fn schedule_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    require_workspace_admin(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).list_export_schedules(&w, &u))
            .await?,
    ))
}

#[derive(Deserialize, Default)]
struct SchedulePatch {
    frequency: Option<String>,
    no_files: Option<bool>,
    keep: Option<u32>,
}

/// `PATCH /workspaces/{w}/export-schedules/{id}`: the fields create takes.
/// A new recurrence re-arms the next run from now.
async fn schedule_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    super::extract::Json(b): super::extract::Json<SchedulePatch>,
) -> ApiResult<Json<Value>> {
    require_workspace_admin(&st, &auth, &w).await?;
    auth.require_write()?;
    let u = auth.user().to_owned();
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).patch_export_schedule(&w, &u, &id, b.frequency.as_deref(), b.no_files, b.keep)
        })
        .await?;
    Ok(Json(c.value))
}

async fn schedule_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    require_workspace_admin(&st, &auth, &w).await?;
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_export_schedule(&w, &u, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The archive of a member holds their messages and, unless it is asked
/// without files, their files: a token needs both reads to start one or to
/// take its link (the profile scope of the route is not enough).
fn member_reads(auth: &Authed, no_files: bool) -> ApiResult<()> {
    auth.require_named(&["history_read"])?;
    if !no_files {
        auth.require_named(&["files_read"])?;
    }
    Ok(())
}

async fn member_start(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    SourceIp(ip): SourceIp,
    RawJson(b): RawJson,
) -> ApiResult<(StatusCode, Json<Value>)> {
    member_reads(&auth, b["no_files"].as_bool().unwrap_or(false))?;
    start(&st, &auth, "member", b, ip).await
}
async fn member_list(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    list(&st, &auth, "member").await
}
async fn member_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
) -> ApiResult<Json<Value>> {
    get_one(&st, &auth, "member", id).await
}
async fn member_link(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
    SourceIp(ip): SourceIp,
) -> ApiResult<Json<Value>> {
    // The archive may hold files: the link needs both reads, unless the export
    // was asked without files.
    let (u, id2) = (auth.user().to_owned(), id.clone());
    let opts: Option<String> = st
        .read(&auth.org, move |s| {
            sql(s).read(|c| {
                Ok(c.query_row(
                    "SELECT options_json FROM export_jobs WHERE id = ?1 AND requester = ?2",
                    params![id2, u],
                    |r| r.get(0),
                )
                .optional()?)
            })
        })
        .await?;
    let no_files = opts
        .and_then(|o| serde_json::from_str::<Value>(&o).ok())
        .is_some_and(|o| o["no_files"].as_bool() == Some(true));
    member_reads(&auth, no_files)?;
    link(&st, &auth, "member", id, ip).await
}

/// The link is the credential: single use, short life, no sign-in needed.
async fn download(
    State(st): State<Arc<AppState>>,
    SourceIp(ip): SourceIp,
    parts: axum::http::request::Parts,
    P(secret): P<String>,
) -> ApiResult<Response> {
    let org = resolve_org(&st, &parts)?;
    let hash = sha256_hex(&secret);
    let now = st.clock.now_us();
    let taken: Option<(String, Option<String>, String, Option<String>)> =
        crate::store::blocking(&org.storage, move |s| {
            sql(s)
                .write(|t| {
                    Ok(t.conn
                        .query_row(
                            "UPDATE export_jobs SET link_hash = NULL, link_expires = NULL
                         WHERE link_hash = ?1 AND link_expires >= ?2 AND state = 'done'
                         RETURNING id, path, scope, schedule",
                            params![hash, now as i64],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?)
                })
                .map(|c| c.value)
        })
        .await?;
    let Some((id, Some(path), scope, schedule)) = taken else {
        return Err(ApiError::not_found("download"));
    };
    let key = path
        .strip_prefix(job::ARCHIVE_PREFIX)
        .ok_or_else(|| ApiError::not_found("download"))?;
    let blobs = crate::store::files_of(&*org.storage)
        .and_then(|f| f.blobs())
        .map_err(|_| ApiError::not_found("download"))?;
    let r = blobs.get_archive(key, None).await;
    let mut record = export_action(
        "export.downloaded",
        Actor::System,
        &id,
        &scope,
        schedule.as_deref(),
    );
    record.ids.insert("via".into(), "link".into());
    record.source_ip = ip;
    if r.is_err() {
        record.outcome = Outcome::Failed;
    }
    st.reads.export(&org.org_id, record);
    let r = r.map_err(|_| ApiError::not_found("download"))?;
    let (len, stream) = (r.total, r.body);
    let mut resp = Response::new(Body::from_stream(stream));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-tar"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"parla-export-{id}.tar\""))
    {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}
