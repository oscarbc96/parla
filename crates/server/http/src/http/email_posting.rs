//! Posting to a conversation by email: the endpoints that manage forwarding
//! addresses and the relay hand-off `POST /v1/inbound/mail` (protocol
//! 9.41).
//!
//! The relay is the operator's mail system. It is trusted with one shared
//! secret, and answers to it never depend on whether an address exists:
//! every mail that is well formed and in size gets `202`, delivered or
//! dropped by policy. Only a storage or internal failure answers `503` with
//! `Retry-After`, so the relay keeps the mail and retries (the Message-ID
//! makes a retry safe).

use std::io;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use protocol::{CreateFile, ErrorCode, PostMessage};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body_, OrgOnly, P, Q};
use crate::inbound_mail::{self as im, Inbound, InboundMailConfig};
use crate::ratelimit::Class;
use crate::state::AppState;
use crate::store::email_posting::{EmailTarget, address_json};
use crate::store::{files_of, sql};

fn not_set_up() -> ApiError {
    ApiError::new(
        ErrorCode::Unsupported,
        "Posting by email is not set up on this server.",
    )
}

// ------------------------------------------------------------ addresses

/// Addresses one person may create in a burst, and the refill per second
/// (ten an hour).
const CREATE_BURST: u32 = 10;
const CREATE_PER_S: f64 = 10.0 / 3600.0;

#[derive(Deserialize)]
pub struct NewAddress {
    conversation: String,
    #[serde(default)]
    allow_bulk: bool,
}

/// The address is in the answer of this call and nowhere else.
pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body_(req): Body_<NewAddress>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let cfg = st.config.inbound_mail.clone().ok_or_else(not_set_up)?;
    let u = auth.user().to_owned();
    // A few addresses at a time: each is a way into a conversation.
    if st.limiter.config().enabled {
        super::commands::take(
            &st,
            &auth.org.org_id,
            "email_address",
            &u,
            CREATE_BURST,
            CREATE_PER_S,
        )?;
    }
    let local = im::new_local_part();
    let hash = im::local_hash(&local);
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).create_email_address(&w, &u, &req.conversation, req.allow_bulk, &hash)
        })
        .await?;
    let mut body = address_json(&c.value);
    body["address"] = json!(cfg.address(&local));
    Ok((StatusCode::CREATED, Json(body)))
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    conversation: Option<String>,
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListQuery>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    st.config.inbound_mail.as_ref().ok_or_else(not_set_up)?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| {
            sql(s).list_email_addresses(&w, &u, admin, q.conversation.as_deref())
        })
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(address_json).collect::<Vec<_>>() }),
    ))
}

pub async fn revoke(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    st.config.inbound_mail.as_ref().ok_or_else(not_set_up)?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).revoke_email_address(&w, &u, admin, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ the relay

const SECRET_HEADER: &str = "x-parla-inbound-secret";
const ENVELOPE_HEADER: &str = "x-parla-envelope-to";

fn accepted() -> (StatusCode, Json<Value>) {
    (StatusCode::ACCEPTED, Json(json!({ "status": "accepted" })))
}

/// Whether the relay sent the configured secret. Both sides are hashed first
/// so the comparison does not depend on the length of either.
fn relay_ok(cfg: &InboundMailConfig, h: &HeaderMap) -> bool {
    use crate::auth::tokens::{ct_eq_str, sha256_hex};
    let given = h
        .get(SECRET_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    ct_eq_str(&sha256_hex(given), &sha256_hex(&cfg.secret)) && !given.is_empty()
}

/// `503` with `Retry-After`: the mail is not lost, the relay tries again.
fn retry_later() -> Response {
    let mut r = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": {
            "code": "unavailable",
            "message": "The mail could not be stored now; try again.",
            "detail": {},
        } })),
    )
        .into_response();
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    r
}

/// A storage or internal failure, as opposed to a policy drop.
fn transient(e: &ApiError) -> bool {
    matches!(
        e.body.error.code,
        ErrorCode::ServerError | ErrorCode::Unavailable
    )
}

pub async fn inbound(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let refused = || ApiError::new(ErrorCode::Unauthenticated, "The relay secret is not valid.");
    let Some(cfg) = st.config.inbound_mail.clone() else {
        return Err(refused());
    };
    if !relay_ok(&cfg, &headers) {
        return Err(refused());
    }
    // The envelope recipient is the only one trusted: the To and Cc headers
    // are the sender's and a mail copied to several addresses would repeat.
    let envelope: Vec<&str> = headers
        .get_all(ENVELOPE_HEADER)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let recipients = im::envelope_recipients(&envelope);
    if recipients.is_empty() {
        return Err(ApiError::invalid(
            "The X-Parla-Envelope-To header names no recipient.",
        ));
    }
    let cap = cfg.max_message_bytes;
    let raw = axum::body::to_bytes(body, cap).await.map_err(|_| {
        ApiError::new(
            ErrorCode::TooLarge,
            format!("The message is over {cap} bytes."),
        )
    })?;
    let mail = tokio::task::spawn_blocking(move || im::parse(&raw))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::invalid("The body is not an RFC 5322 message."))?;
    let mut locals: Vec<String> = vec![];
    for r in &recipients {
        if let Some(l) = im::local_at(r, &cfg.domain)
            && !locals.contains(&l)
        {
            locals.push(l);
        }
    }
    let mail = Arc::new(mail);
    let mut retry = false;
    for local in locals {
        if let Err(e) = deliver_one(&st, &org, &mail, &local).await {
            // Never the address, never the sender: the log is no probe either.
            st.ops
                .log
                .info("inbound mail dropped", &[("reason", &e.body.error.message)]);
            retry |= transient(&e);
        }
    }
    Ok(if retry {
        retry_later()
    } else {
        accepted().into_response()
    })
}

/// Posts `mail` through the address `local` names, or drops it. Errors are
/// only for the log: the relay never sees them.
async fn deliver_one(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    mail: &Arc<Inbound>,
    local: &str,
) -> ApiResult<()> {
    let hash = im::local_hash(local);
    let Some(target) = st
        .read(org, move |s| sql(s).email_address_by_hash(&hash))
        .await?
    else {
        return Ok(());
    };
    if target.revoked || target.disabled {
        return Ok(());
    }
    // Automatic replies and bulk mail would make loops and noise.
    if mail.auto_submitted || mail.null_return_path || (mail.bulk && !target.allow_bulk) {
        return Ok(());
    }
    if let Some(own) = st
        .config
        .mail
        .as_ref()
        .and_then(|m| crate::auth::smtp::split_mailbox(&m.from).ok())
        && own.1.eq_ignore_ascii_case(mail.from.trim())
    {
        return Ok(());
    }
    let mid = mail
        .message_id
        .as_deref()
        .map(crate::auth::tokens::sha256_hex);
    if let Some(m) = &mid {
        let (id, m) = (target.id.clone(), m.clone());
        if st.read(org, move |s| sql(s).email_seen(&id, &m)).await? {
            return Ok(());
        }
    }
    let lim = &st.limiter;
    if lim.config().enabled {
        let key = lim.key(
            "inbound",
            Class::Write,
            &format!("{}\u{0}{}", org.org_id, target.id),
        );
        if lim
            .take(
                key,
                Class::Write,
                lim.config().inbound_mail,
                st.clock.now_us(),
            )
            .is_err()
        {
            return Ok(());
        }
    }
    // The creator may post now? (Disables the address when they may not.)
    let id = target.id.clone();
    if !st.commit(org, move |s| sql(s).email_gate(&id)).await?.value {
        return Ok(());
    }
    let hctx = st.hook_ctx(
        &org.org_id,
        &target.workspace,
        &target.conversation,
        &format!("email:{}", target.id),
    );
    let max_text = st.config.limits.message_bytes as usize;
    let attached = ingest_attachments(st, org, &target, mail, max_text).await;
    let mut file_ids = attached.ids.clone();
    let outcome = post_it(
        st,
        org,
        &target,
        mail,
        &hctx,
        attached,
        &mut file_ids,
        mid,
        max_text,
    )
    .await;
    match outcome {
        Ok(Some((_, m))) => {
            st.hooks_after(hctx, parla_server_ext::MessageChange::Posted(m));
            Ok(())
        }
        other => {
            // Dropped or failed: the files uploaded for it would stay and count
            // against the quota.
            remove_files(st, org, &target, &file_ids).await;
            other.map(|_| ())
        }
    }
}

/// Everything after the uploads: fits the body beside the notes, attaches the
/// full text of a cut body, lets the hooks see the final text, posts.
/// `file_ids` grows with every file uploaded, so the caller can remove them
/// when the mail is dropped.
#[allow(clippy::too_many_arguments)]
async fn post_it(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    target: &EmailTarget,
    mail: &Arc<Inbound>,
    hctx: &parla_server_ext::HookContext,
    attached: Attached,
    file_ids: &mut Vec<String>,
    mid: Option<String>,
    max_text: usize,
) -> ApiResult<Option<(String, protocol::Message)>> {
    // The body is cut to the limit before it is rendered, on the blocking
    // pool: a huge body costs a copy, not millions of nodes.
    let (m2, notes, on_behalf) = (
        Arc::clone(mail),
        attached.notes.clone(),
        target.creator_name.clone(),
    );
    let (shown, truncated) = tokio::task::spawn_blocking(move || {
        let header = im::Header {
            subject: &m2.subject,
            from: &m2.from,
            on_behalf_of: &on_behalf,
        };
        im::fit_body(&header, &m2.body, max_text, &notes)
    })
    .await
    .map_err(|_| ApiError::new(ErrorCode::ServerError, "Internal server error."))?;
    let mut notes = attached.notes;
    if truncated
        && let Err(note) = attach_full_text(st, org, target, mail, attached.allowed, file_ids).await
    {
        notes.push(note);
    }
    let (m2, on_behalf) = (Arc::clone(mail), target.creator_name.clone());
    let mut content = tokio::task::spawn_blocking(move || {
        let header = im::Header {
            subject: &m2.subject,
            from: &m2.from,
            on_behalf_of: &on_behalf,
        };
        im::render_fitting(&header, &shown, truncated, &notes, max_text)
    })
    .await
    .map_err(|_| ApiError::new(ErrorCode::ServerError, "Internal server error."))?;
    // Message hooks see the text that will be posted, all of it: subject,
    // sender line, notes and body (same veto and rewrite as any other post).
    if st.has_hooks() {
        let plain = crate::store::plain_text(&content);
        let post = st
            .hook_post(
                hctx,
                PostMessage {
                    text: Some(plain.clone()),
                    ..Default::default()
                },
            )
            .await?;
        match post.text {
            Some(t) if t == plain => {}
            Some(t) if !t.trim().is_empty() => content = im::from_text(&t, max_text),
            _ => return Ok(None),
        }
    }
    let (id, m2) = (target.id.clone(), mid);
    let ids = file_ids.clone();
    let posted = st
        .commit(org, move |s| {
            sql(s).deliver_email(&id, m2.as_deref(), content, &ids)
        })
        .await?
        .value;
    Ok(posted)
}

/// What the attachments came to.
struct Attached {
    ids: Vec<String>,
    /// The note naming files that were left out, when any.
    notes: Vec<String>,
    /// The creator may upload.
    allowed: bool,
}

/// Uploads the attachments as files of the address's creator through the
/// normal upload path, so the quota, the size rule and the type sniffing
/// apply. What cannot be attached is named in a note.
async fn ingest_attachments(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    target: &EmailTarget,
    mail: &Inbound,
    max_text: usize,
) -> Attached {
    let (ws, user) = (target.workspace.clone(), target.created_by.clone());
    let allowed = {
        let (w, u) = (ws.clone(), user.clone());
        match st.read(org, move |s| s.workspace_role(&w, &u)).await {
            Ok(Some(role)) => crate::services::policy::policies_for(&role).can("upload"),
            _ => false,
        }
    };
    let per_message = st.config.limits.files_per_message as usize;
    // One place is kept for the full text of a body that may be cut.
    let may_cut = mail.body.len() + 600 > max_text;
    let room = per_message.saturating_sub(usize::from(may_cut));
    let mut ids = vec![];
    let mut skipped: Vec<String> = vec![];
    for f in &mail.files {
        if !allowed {
            skipped.push(format!("{} (uploads are not allowed)", f.name));
            continue;
        }
        if ids.len() >= room {
            skipped.push(format!("{} (too many files)", f.name));
            continue;
        }
        let bytes = axum::body::Bytes::copy_from_slice(&f.bytes);
        match upload(st, org, &ws, &user, &f.name, &f.mime, bytes).await {
            Ok(id) => ids.push(id),
            Err(why) => skipped.push(format!("{} ({why})", f.name)),
        }
    }
    let mut notes = vec![];
    if !skipped.is_empty() {
        let cap = im::notes_reserve(max_text).saturating_sub(100).max(40);
        let mut s = format!("Files not attached: {}.", skipped.join(", "));
        if s.len() > cap {
            let mut n = cap;
            while !s.is_char_boundary(n) {
                n -= 1;
            }
            s.truncate(n);
            s.push_str("...");
        }
        notes.push(s);
    }
    Attached {
        ids,
        notes,
        allowed,
    }
}

/// Attaches the whole text of a cut body, streaming the original bytes. The
/// error is the note to add.
async fn attach_full_text(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    target: &EmailTarget,
    mail: &Inbound,
    allowed: bool,
    file_ids: &mut Vec<String>,
) -> Result<(), String> {
    if !allowed {
        return Err("The full text could not be attached.".to_owned());
    }
    if file_ids.len() >= st.config.limits.files_per_message as usize {
        return Err("The full text could not be attached (too many files).".to_owned());
    }
    let name = full_text_name(&mail.subject);
    let bytes = axum::body::Bytes::copy_from_slice(mail.body.as_bytes());
    match upload(
        st,
        org,
        &target.workspace,
        &target.created_by,
        &name,
        "text/plain",
        bytes,
    )
    .await
    {
        Ok(id) => {
            file_ids.push(id);
            Ok(())
        }
        Err(why) => Err(format!("The full text could not be attached ({why}).")),
    }
}

/// Deletes files uploaded for a mail that was not posted. Best effort: the
/// daily sweep of unattached files is the backstop.
async fn remove_files(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    target: &EmailTarget,
    ids: &[String],
) {
    for id in ids {
        let (w, u, f) = (
            target.workspace.clone(),
            target.created_by.clone(),
            id.clone(),
        );
        let _ = st
            .commit(org, move |s| files_of(s)?.delete_file(&w, &u, false, &f))
            .await;
    }
}

/// `message.txt`, or the subject as a file name.
fn full_text_name(subject: &str) -> String {
    let base: String = subject
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect::<String>()
        .trim()
        .chars()
        .take(60)
        .collect();
    if base.is_empty() {
        "message.txt".to_owned()
    } else {
        format!("{base}.txt")
    }
}

/// The three upload steps for `bytes`, as `user`. The error is a few words
/// for the notes.
async fn upload(
    st: &Arc<AppState>,
    org: &super::extract::Org,
    ws: &str,
    user: &str,
    name: &str,
    mime: &str,
    bytes: axum::body::Bytes,
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("empty".into());
    }
    let why = |e: ApiError| match e.body.error.code {
        ErrorCode::TooLarge if e.body.error.detail["policy"] == "storage_quota" => {
            "the storage quota is used up".to_owned()
        }
        ErrorCode::TooLarge => "too large".to_owned(),
        _ => "not accepted".to_owned(),
    };
    let req = CreateFile {
        name: name.to_owned(),
        mime: mime.to_owned(),
        size: bytes.len() as u64,
        idempotency_key: None,
        clip: None,
    };
    let (w, u) = (ws.to_owned(), user.to_owned());
    let ticket = st
        .read(org, move |s| files_of(s)?.create_file(&w, &u, req))
        .await
        .map_err(|e| why(e.into()))?;
    let (w, f, token) = (ws.to_owned(), ticket.file.id.clone(), ticket.token.clone());
    let claim = st
        .read(org, move |s| files_of(s)?.claim_upload(&w, &f, &token))
        .await
        .map_err(|e| why(e.into()))?;
    let body: crate::blob::BlobBody =
        Box::pin(stream::once(async move { Ok::<_, io::Error>(bytes) }));
    super::files::store_stream(st, org, ws, &ticket.file.id, &claim, body)
        .await
        .map_err(why)?;
    let (w, u, f) = (ws.to_owned(), user.to_owned(), ticket.file.id.clone());
    st.read(org, move |s| files_of(s)?.complete_file(&w, &u, &f))
        .await
        .map_err(|e| why(e.into()))?;
    Ok(ticket.file.id)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/v1/workspaces/{w}/email-addresses", get(list).post(create))
        .route("/v1/workspaces/{w}/email-addresses/{id}", delete(revoke))
        .route("/v1/inbound/mail", post(inbound))
}
