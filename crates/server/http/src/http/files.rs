//! File endpoints (protocol 9.2): create, upload, complete, metadata, content
//! with ranges and thumbnails, delete, and workspace storage accounting.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use futures_util::StreamExt;
use parla_server_ext::{Actor, NewAction, Outcome};
use protocol::{CreateFile, ErrorCode, File, UploadTarget, UploadTicket};
use serde::Deserialize;

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Bd, OrgOnly, P, Q, SourceIp};
use crate::blob::media::{
    self, DIMENSION_HEAD_BYTES, THUMB_MAX_PIXELS, THUMB_MAX_SOURCE_BYTES, THUMB_WIDTHS,
};
use crate::blob::{BlobBody, BlobError, BlobStore, body_of, read_bounded};
use crate::services::policy;
use crate::state::AppState;
use crate::store::{FileBlob, PreviewRow, ThumbRow, files_of, sql};

const THUMB_BUDGET: Duration = Duration::from_secs(10);

fn is_admin(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Bd(req): Bd<CreateFile>,
) -> ApiResult<(StatusCode, Json<UploadTicket>)> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    if !policy::policies_for(&role).can("upload") {
        return Err(
            ApiError::new(ErrorCode::Forbidden, "Uploads are not allowed.").with_policy("upload"),
        );
    }
    let (u, w2) = (auth.user().to_owned(), w.clone());
    let up = st
        .read(&auth.org, move |s| files_of(s)?.create_file(&w2, &u, req))
        .await?;
    let url = format!(
        "{}/v1/workspaces/{w}/files/{}/upload/{}",
        st.public_url(&auth.org.org_id),
        up.file.id,
        up.token
    );
    let mut headers = std::collections::BTreeMap::new();
    headers.insert(
        "Content-Type".to_owned(),
        "application/octet-stream".to_owned(),
    );
    Ok((
        StatusCode::CREATED,
        Json(UploadTicket {
            file: up.file,
            upload: UploadTarget {
                url,
                method: "PUT".into(),
                headers,
            },
        }),
    ))
}

pub(super) fn blob_err(e: BlobError) -> ApiError {
    match e {
        BlobError::TooLarge => ApiError::new(
            ErrorCode::TooLarge,
            "The upload is larger than the declared size.",
        ),
        BlobError::SizeMismatch => {
            ApiError::field("size", "The upload is smaller than the declared size.")
        }
        BlobError::Io(_) => ApiError::invalid("The upload was interrupted."),
        _ => ApiError::new(ErrorCode::ServerError, "Internal server error."),
    }
}

async fn read_range(blobs: &dyn BlobStore, key: &str, n: u64) -> Result<Vec<u8>, BlobError> {
    let r = blobs.get(key, Some((0, n))).await?;
    let mut out = Vec::new();
    let mut body = r.body;
    while let Some(c) = body.next().await {
        out.extend_from_slice(&c?);
    }
    Ok(out)
}

/// Step 2: the bytes. Authorised by the single-use token in the path.
pub async fn upload(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P((w, f, token)): P<(String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<StatusCode> {
    let (w2, f2) = (w.clone(), f.clone());
    let claim = st
        .read(&org, move |s| files_of(s)?.claim_upload(&w2, &f2, &token))
        .await?;
    if let Some(n) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if n > claim.size {
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                "The upload is larger than the declared size.",
            ));
        }
        if n != claim.size {
            return Err(ApiError::field(
                "size",
                "The upload is smaller than the declared size.",
            ));
        }
    }
    let stream: BlobBody = Box::pin(body.into_data_stream().map(|r| r.map_err(io::Error::other)));
    store_stream(&st, &org, &w, &f, &claim, stream).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Writes the bytes of a claimed upload to the blob store and records what
/// the server decided about them (type, size of an image, text preview).
/// Shared by the upload endpoint and posting by email.
pub(super) async fn store_stream(
    st: &AppState,
    org: &super::extract::Org,
    w: &str,
    f: &str,
    claim: &crate::store::UploadClaim,
    stream: BlobBody,
) -> ApiResult<()> {
    let blobs = st.read(org, |s| files_of(s)?.blobs()).await?;
    let put = blobs
        .put(stream, claim.size, Some(claim.size))
        .await
        .map_err(blob_err)?;
    let sniffed = media::sniff(&put.head, &claim.declared_mime);
    let (mut width, mut height) = (None, None);
    if sniffed.kind == "image"
        && media::thumbnailable(&sniffed.mime)
        && let Ok(head) = read_range(&*blobs, &put.key, DIMENSION_HEAD_BYTES).await
    {
        let dims = tokio::task::spawn_blocking(move || media::dimensions(&head))
            .await
            .ok()
            .flatten();
        if let Some((a, b)) = dims {
            width = Some(a);
            height = Some(b);
        }
    }
    let preview = if sniffed.kind == "snippet" {
        media::preview(&put.head)
    } else {
        None
    };
    let meta = crate::store::UploadMeta {
        mime: sniffed.mime,
        kind: sniffed.kind,
        width,
        height,
        preview,
    };
    let (w, f) = (w.to_owned(), f.to_owned());
    let queue_file = f.clone();
    st.read(org, move |s| {
        let fs = files_of(s)?;
        let r = fs.finish_upload(&w, &f, &put, &meta);
        if r.is_err() {
            let _ = fs.release_blob(&put.key);
        }
        r
    })
    .await?;
    // Reading the text of the file is a job of its own: never part of the
    // upload, and a failure to queue it does not fail the upload.
    let (f, now) = (queue_file, st.clock.now_us());
    let org = org.clone();
    if st
        .commit(&org, move |s| sql(s).file_text_queue(&f, now))
        .await
        .is_ok_and(|c| c.value)
    {
        st.jobs.wake_org(&org.org_id);
    }
    Ok(())
}

pub async fn complete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<Json<File>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| files_of(s)?.complete_file(&w, &u, &f))
            .await?,
    ))
}

pub async fn get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<Json<File>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| files_of(s)?.get_file(&w, &u, &f))
            .await?,
    ))
}

pub async fn patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    Bd(req): Bd<protocol::PatchFile>,
) -> ApiResult<Json<File>> {
    auth.require_write()?;
    let Some(title) = req.title else {
        return Err(ApiError::field(
            "title",
            "title is required (null clears it).",
        ));
    };
    let role = workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin = is_admin(&role);
    let r = st
        .commit(&auth.org, move |s| {
            files_of(s)?.set_file_title(&w, &u, admin, &f, title)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin = is_admin(&role);
    st.commit(&auth.org, move |s| {
        files_of(s)?.delete_file(&w, &u, admin, &f)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Admins: bytes used and the quota of the workspace.
pub async fn storage(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<crate::store::FileUsage>> {
    let role = workspace_role(&st, &auth, &w).await?;
    if !is_admin(&role) {
        return Err(
            ApiError::new(ErrorCode::Forbidden, "Only admins can see storage use.")
                .with_policy("manage_workspace"),
        );
    }
    Ok(Json(
        st.read(&auth.org, move |s| files_of(s)?.usage(&w)).await?,
    ))
}

#[derive(Deserialize, Default)]
pub struct ContentParams {
    w: Option<u32>,
}

pub(super) fn quote_etag(s: &str) -> String {
    format!("\"{s}\"")
}

fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `attachment` with an ASCII fallback and the UTF-8 name of RFC 6266.
pub(super) fn disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " .-_()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        pct(name)
    )
}

pub(super) enum Rng {
    All,
    Part(u64, u64),
    Bad,
}

pub(super) fn parse_range(h: Option<&str>, total: u64) -> Rng {
    let Some(spec) = h.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return Rng::All;
    };
    if spec.contains(',') {
        return Rng::All;
    }
    let Some((a, b)) = spec.split_once('-') else {
        return Rng::All;
    };
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => match n.parse::<u64>() {
            Ok(n) if n > 0 => (total.saturating_sub(n), total),
            _ => return Rng::Bad,
        },
        (s, "") => match s.parse::<u64>() {
            Ok(s) => (s, total),
            Err(_) => return Rng::All,
        },
        (s, e) => match (s.parse::<u64>(), e.parse::<u64>()) {
            (Ok(s), Ok(e)) if s <= e => (s, e.saturating_add(1).min(total)),
            _ => return Rng::All,
        },
    };
    if start >= total {
        Rng::Bad
    } else {
        Rng::Part(start, end)
    }
}

async fn thumbnail(
    st: &AppState,
    auth: &Authed,
    blobs: &Arc<dyn BlobStore>,
    blob: &FileBlob,
    w: u32,
) -> ApiResult<ThumbRow> {
    let too_big = || ApiError::new(ErrorCode::TooLarge, "The image is too large to thumbnail.");
    if blob.size > THUMB_MAX_SOURCE_BYTES {
        return Err(too_big());
    }
    if let (Some(a), Some(b)) = (blob.width, blob.height)
        && u64::from(a) * u64::from(b) > THUMB_MAX_PIXELS
    {
        return Err(too_big());
    }
    let sha = blob.sha256.clone();
    let permits = st
        .read(&auth.org, |s| Ok(files_of(s)?.thumb_permits()))
        .await?;
    let permit = permits
        .acquire_owned()
        .await
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "Try again shortly."))?;
    let s2 = sha.clone();
    if let Some(row) = st
        .read(&auth.org, move |s| files_of(s)?.thumb_lookup(&s2, w))
        .await?
    {
        return Ok(row);
    }
    let bytes = read_bounded(&**blobs, &sha, THUMB_MAX_SOURCE_BYTES)
        .await
        .map_err(blob_err)?;
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        media::thumbnail(&bytes, w)
    });
    let thumb = match tokio::time::timeout(THUMB_BUDGET, job).await {
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "Making the thumbnail took too long.",
            ));
        }
        Ok(Err(_)) => {
            return Err(ApiError::new(
                ErrorCode::ServerError,
                "Internal server error.",
            ));
        }
        Ok(Ok(Err(media::ThumbError::TooLarge))) => return Err(too_big()),
        Ok(Ok(Err(media::ThumbError::Undecodable))) => {
            return Err(ApiError::new(
                ErrorCode::Unsupported,
                "The image cannot be decoded.",
            ));
        }
        Ok(Ok(Ok(t))) => t,
    };
    let put = blobs
        .put(body_of(thumb.bytes), 16 * 1024 * 1024, None)
        .await
        .map_err(blob_err)?;
    let row = ThumbRow {
        key: put.key,
        width: thumb.width,
        height: thumb.height,
        mime: thumb.mime.to_owned(),
    };
    let r2 = row.clone();
    st.read(&auth.org, move |s| files_of(s)?.thumb_record(&sha, w, &r2))
        .await?;
    Ok(row)
}

pub(super) fn security(h: &mut HeaderMap) {
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
}

pub async fn content(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    Q(q): Q<ContentParams>,
    method: Method,
    SourceIp(ip): SourceIp,
    req: HeaderMap,
) -> ApiResult<Response> {
    let u = auth.user().to_owned();
    // A thumbnail or a `HEAD` is not a download.
    let record = (q.w.is_none() && method != Method::HEAD).then(|| {
        let mut a = NewAction::new("file.downloaded", Actor::User(u.clone()), "file", &f);
        a.workspace = Some(w.clone());
        a.source_ip = ip;
        a
    });
    let found = st
        .read(&auth.org, move |s| files_of(s)?.file_blob(&w, &u, &f))
        .await;
    let blob = match found {
        Ok(b) => b,
        Err(e) => {
            let e = ApiError::from(e);
            if let Some(mut a) = record
                && matches!(
                    e.status,
                    StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE
                )
            {
                a.outcome = Outcome::Denied;
                st.reads.file(&auth.org.org_id, a, false);
            }
            return Err(e);
        }
    };
    let blobs = st.read(&auth.org, |s| files_of(s)?.blobs()).await?;
    let (key, mime, etag) = match q.w {
        None => (
            blob.sha256.clone(),
            blob.mime.clone(),
            quote_etag(&blob.sha256),
        ),
        Some(w) => {
            if !THUMB_WIDTHS.contains(&w) {
                return Err(ApiError::field("w", "w must be 64, 360, 720 or 1280."));
            }
            if !media::thumbnailable(&blob.mime) {
                return Err(ApiError::unsupported());
            }
            let sha = blob.sha256.clone();
            let cached = st
                .read(&auth.org, move |s| files_of(s)?.thumb_lookup(&sha, w))
                .await?;
            let row = match cached {
                Some(r) => r,
                None => thumbnail(&st, &auth, &blobs, &blob, w).await?,
            };
            let etag = quote_etag(&format!("{}-w{w}", blob.sha256));
            (row.key, row.mime, etag)
        }
    };
    let mut headers = HeaderMap::new();
    security(&mut headers);
    headers.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    if req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
    {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        *r.headers_mut() = headers;
        return Ok(r);
    }
    let served = if media::is_active_content(&mime) {
        "application/octet-stream"
    } else {
        mime.as_str()
    };
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(served).unwrap());
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition(&blob.name))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let range_h = req.get(header::RANGE).and_then(|v| v.to_str().ok());
    let probe = match blobs.get(&key, Some((0, 0))).await {
        Ok(probe) => probe,
        Err(e) => {
            if let Some(mut a) = record {
                a.outcome = Outcome::Failed;
                st.reads.file(&auth.org.org_id, a, false);
            }
            return Err(blob_err(e));
        }
    };
    let total = probe.total;
    drop(probe);
    let (status, range) = match parse_range(range_h, total) {
        Rng::All => (StatusCode::OK, None),
        Rng::Part(a, b) => (StatusCode::PARTIAL_CONTENT, Some((a, b))),
        Rng::Bad => {
            headers.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
            );
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            *r.headers_mut() = headers;
            return Ok(r);
        }
    };
    let read = blobs.get(&key, range).await;
    if let Some(mut a) = record {
        if read.is_err() {
            a.outcome = Outcome::Failed;
        }
        st.reads
            .file(&auth.org.org_id, a, status == StatusCode::PARTIAL_CONTENT);
    }
    let read = read.map_err(blob_err)?;
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(read.end - read.start),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {}-{}/{total}", read.start, read.end - 1))
                .unwrap(),
        );
    }
    let mut r = Response::new(Body::from_stream(read.body));
    *r.status_mut() = status;
    *r.headers_mut() = headers;
    Ok(r)
}

// ------------------------------------------------------------- previews

/// Width of a stored preview: the largest thumbnail width.
const PREVIEW_WIDTH: u32 = 1280;

/// `PUT /files/{id}/preview`: the uploader's client attaches an image that
/// stands for a file the server cannot render (a PDF page, a video frame).
/// The bytes are sniffed, decoded under the thumbnail limits and re-encoded,
/// so nothing the client sent is served as it came.
pub async fn put_preview(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    body: Body,
) -> ApiResult<Json<File>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let (w2, u2, f2) = (w.clone(), u.clone(), f.clone());
    let target = st
        .read(&auth.org, move |s| sql(s).file_preview_check(&w2, &u2, &f2))
        .await?;
    if target.kind == "image" {
        return Err(ApiError::unsupported());
    }
    let bytes = axum::body::to_bytes(body, THUMB_MAX_SOURCE_BYTES as usize)
        .await
        .map_err(|_| ApiError::new(ErrorCode::TooLarge, "The preview image is too large."))?
        .to_vec();
    if bytes.is_empty() {
        return Err(ApiError::invalid("The body is empty."));
    }
    let sniffed = media::sniff(&bytes[..bytes.len().min(4096)], "");
    if !media::thumbnailable(&sniffed.mime) {
        return Err(ApiError::invalid(
            "The preview must be a PNG, JPEG, GIF or WebP image.",
        ));
    }
    let permits = st
        .read(&auth.org, |s| Ok(files_of(s)?.thumb_permits()))
        .await?;
    let permit = permits
        .acquire_owned()
        .await
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "Try again shortly."))?;
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        media::thumbnail(&bytes, PREVIEW_WIDTH)
    });
    let thumb = match tokio::time::timeout(THUMB_BUDGET, job).await {
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "Making the preview took too long.",
            ));
        }
        Ok(Err(_)) => {
            return Err(ApiError::new(
                ErrorCode::ServerError,
                "Internal server error.",
            ));
        }
        Ok(Ok(Err(media::ThumbError::TooLarge))) => {
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                "The image is too large to use as a preview.",
            ));
        }
        Ok(Ok(Err(media::ThumbError::Undecodable))) => {
            return Err(ApiError::invalid("The image cannot be decoded."));
        }
        Ok(Ok(Ok(t))) => t,
    };
    let blobs = st.read(&auth.org, |s| files_of(s)?.blobs()).await?;
    let size = thumb.bytes.len() as u64;
    let put = blobs
        .put(body_of(thumb.bytes), 16 * 1024 * 1024, None)
        .await
        .map_err(blob_err)?;
    let row = PreviewRow {
        key: put.key.clone(),
        mime: thumb.mime.to_owned(),
        width: thumb.width,
        height: thumb.height,
        size,
    };
    let (w2, f2, key) = (w.clone(), f.clone(), put.key);
    let res = st
        .commit(&auth.org, move |s| {
            let r = sql(s).file_preview_set(&w2, &u, &f2, &row);
            if r.is_err() {
                let _ = files_of(s)?.release_blob(&key);
            }
            r
        })
        .await?;
    Ok(Json(res.value))
}

/// `GET /files/{id}/preview`: the preview image, to whoever may see the file.
pub async fn get_preview(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, f)): P<(String, String)>,
    req: HeaderMap,
) -> ApiResult<Response> {
    let u = auth.user().to_owned();
    let (key, mime) = st
        .read(&auth.org, move |s| sql(s).file_preview_blob(&w, &u, &f))
        .await?;
    let blobs = st.read(&auth.org, |s| files_of(s)?.blobs()).await?;
    let etag = quote_etag(&key);
    let mut headers = HeaderMap::new();
    security(&mut headers);
    headers.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    if req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
    {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        *r.headers_mut() = headers;
        return Ok(r);
    }
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap());
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"preview\""),
    );
    let read = blobs.get(&key, None).await.map_err(blob_err)?;
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(read.end - read.start),
    );
    let mut r = Response::new(Body::from_stream(read.body));
    *r.headers_mut() = headers;
    Ok(r)
}
