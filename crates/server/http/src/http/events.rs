//! The event socket (protocol 10): `hello`, `reset` or replay, then live.
//!
//! Order of operations is what makes it lossless: register with the fan-out
//! first, read the log head, replay in pages, and drop live frames whose
//! `seq` the socket already sent.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use parla_server_ext::OrgContext;
use protocol::{ClientFrame, ServerFrame};
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;

use super::discovery::workspace_role;
use super::error::ApiResult;
use super::extract::{Authed, MaybeAuthed, OrgOnly, P, Q, SourceIp, bearer};
use super::pages::ClientAddr;
use super::recheck::{Checks, Schedule, Subject};
use crate::ratelimit::Class;
use crate::realtime::{Registration, WsKey};
use crate::state::AppState;
use crate::store::{Resume, Storage, blocking, sql};

#[derive(Deserialize, Default)]
pub struct EventsParams {
    after: Option<u64>,
    epoch: Option<String>,
    /// The client's id for this connection (echo suppression).
    connection: Option<String>,
}

/// Failed handshakes (no first frame in time, a bad frame, a refused token)
/// one address may make before it is refused; a signed-in socket costs
/// nothing. The bucket refills one per ten seconds.
const HANDSHAKE_BURST: u32 = 60;
const HANDSHAKE_PER_S: f64 = 0.1;
const HANDSHAKE_KIND: &str = "events-handshake";
/// How long a socket whose access ended may take to read its close frame.
const CUT_WAIT: Duration = Duration::from_secs(1);
/// The largest first frame: a token in a small JSON object.
const MAX_AUTH_FRAME: usize = 4 * 1024;

/// What the first frame of a socket without a header says.
#[derive(Deserialize)]
struct AuthFrame {
    #[serde(rename = "type")]
    kind: String,
    token: String,
}

#[allow(clippy::too_many_arguments)]
pub async fn events(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    MaybeAuthed(auth): MaybeAuthed,
    ClientAddr(addr): ClientAddr,
    SourceIp(ip): SourceIp,
    uri: Uri,
    headers: HeaderMap,
    P(w): P<String>,
    Q(q): Q<EventsParams>,
    upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
    let upgrade = super::small_buffers(upgrade.max_message_size(64 * 1024));
    match auth {
        Some(auth) => {
            let token = bearer(&headers).unwrap_or_default().to_owned();
            let (org, who) = who_of(&st, auth, token, &w).await?;
            Ok(upgrade.on_upgrade(move |socket| run(st, org, w, who, q, socket)))
        }
        // A browser cannot set the header: the token comes in the first
        // frame, never in the URL. An address whose handshakes keep failing
        // is refused; only failures are charged (see `charge`).
        None => {
            let subject = format!("{}\u{0}{addr}", org.org_id);
            let key = st.limiter.key(HANDSHAKE_KIND, Class::Write, &subject);
            st.limiter
                .peek(key, Class::Write, st.clock.now_us())
                .map_err(|l| {
                    super::call_guests::limited(json!({ "retry_after_s": l.retry_after_s }))
                })?;
            let path = uri.path().to_owned();
            Ok(upgrade.on_upgrade(move |socket| framed(st, org, path, w, q, socket, subject, ip)))
        }
    }
}

/// Who a request is, as far as the socket needs: membership checked, the
/// token's scope and the guest's end date read.
async fn who_of(
    st: &Arc<AppState>,
    auth: Authed,
    bearer: String,
    w: &str,
) -> ApiResult<(OrgContext<dyn Storage>, Who)> {
    workspace_role(st, &auth, w).await?;
    let admin = auth.has_scope("admin");
    let Authed {
        org,
        principal,
        source_ip,
    } = auth;
    // A guest's membership may end on a date: the socket ends with it.
    let member_expires_us = {
        let (ws, u) = (w.to_owned(), principal.user_id.clone());
        blocking(&org.storage, move |s| {
            crate::store::sql(s).member_expiry(&ws, &u)
        })
        .await?
    };
    // A personal or bot token hears the events its scopes cover.
    let scope = principal
        .device_id
        .starts_with(crate::auth::pat::ID_PREFIX)
        .then(|| principal.scope.clone());
    let who = Who {
        member_expires_us,
        user: principal.user_id,
        device: principal.device_id,
        expires_us: principal.expires_us,
        scope,
        admin,
        bearer,
        ip: source_ip,
    };
    Ok((org, who))
}

/// Charges one failed handshake to the address's bucket.
fn charge(st: &AppState, subject: &str) {
    let _ = super::call_guests::take(
        st,
        HANDSHAKE_KIND,
        subject,
        HANDSHAKE_BURST,
        HANDSHAKE_PER_S,
    );
}

/// A socket opened without a header: waits for `{ "type": "auth", "token" }`
/// (closing `1008` when it does not come in time or is not that), signs it in
/// as a request with the header would be (`4001` for an expired token, `4003`
/// for any other refusal, `1013` when the server cannot check the token right
/// now), then serves it. A failed or timed-out handshake is charged to the
/// address's bucket; a signed-in socket is not.
#[allow(clippy::too_many_arguments)]
async fn framed(
    st: Arc<AppState>,
    org: OrgContext<dyn Storage>,
    path: String,
    w: String,
    q: EventsParams,
    mut socket: WebSocket,
    subject: String,
    ip: Option<std::net::IpAddr>,
) {
    let first = tokio::time::timeout(st.config.events_auth_wait, socket.recv()).await;
    let token = match first {
        Ok(Some(Ok(Message::Text(t)))) if t.len() <= MAX_AUTH_FRAME => {
            serde_json::from_str::<AuthFrame>(t.as_str())
                .ok()
                .filter(|f| f.kind == "auth" && !f.token.is_empty())
                .map(|f| f.token)
        }
        _ => None,
    };
    let Some(token) = token else {
        charge(&st, &subject);
        let _ = socket.send(close(1008)).await;
        return;
    };
    let authed =
        Authed::from_token(&st, org, &token, &axum::http::Method::GET, &path, None, ip).await;
    let who = match authed {
        Ok(a) => who_of(&st, a, token, &w).await,
        Err(e) => Err(e),
    };
    match who {
        Ok((org, who)) => run(st, org, w, who, q, socket).await,
        Err(e) => {
            let code = match e.body.error.code {
                protocol::ErrorCode::TokenExpired => 4001,
                // Not the token's fault: the client may try again.
                protocol::ErrorCode::ServerError => 1013,
                _ => 4003,
            };
            if code != 1013 {
                charge(&st, &subject);
            }
            let _ = socket.send(close(code)).await;
        }
    }
}

fn text(frame: &ServerFrame) -> Message {
    Message::Text(serde_json::to_string(frame).unwrap_or_default().into())
}

fn close(code: u16) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: "".into(),
    }))
}

struct Out<'a> {
    socket: &'a mut WebSocket,
    write_timeout: Duration,
    last_out: Instant,
    /// The regular check of the socket's access. It goes on beside every send:
    /// a peer that reads slowly holds up its frames, not the check.
    checks: Checks,
    /// Access ended and the close frame was tried: nothing more goes out.
    cut: bool,
}

impl Out<'_> {
    /// Sends one message; false when the peer is gone or too slow, or when its
    /// access ended meanwhile.
    async fn send(&mut self, m: Message) -> bool {
        if self.cut {
            return false;
        }
        self.last_out = Instant::now();
        tokio::select! {
            biased;
            sent = tokio::time::timeout(self.write_timeout, self.socket.send(m)) => {
                matches!(sent, Ok(Ok(())))
            }
            code = self.checks.ended() => {
                self.cut(code).await;
                false
            }
        }
    }

    /// Sends one queued frame, which waits for the check that is due: it may be
    /// from after access ended.
    async fn queued(&mut self, m: Message) -> bool {
        if self.cut {
            return false;
        }
        if let Some(code) = self.checks.settled().await {
            self.cut(code).await;
            return false;
        }
        self.send(m).await
    }

    /// Access ended: nothing queued goes out first, and a peer that does not
    /// read misses the code.
    async fn cut(&mut self, code: u16) {
        self.cut = true;
        let _ = tokio::time::timeout(CUT_WAIT, self.socket.send(close(code))).await;
    }
}

/// Who opened a socket and when its token ends.
struct Who {
    member_expires_us: Option<u64>,
    user: String,
    device: String,
    expires_us: Option<u64>,
    scope: Option<String>,
    /// The session or token holds the `admin` scope.
    admin: bool,
    /// The token itself, to check it again while the socket is open. Never
    /// logged.
    bearer: String,
    /// The address the socket was opened from.
    ip: Option<std::net::IpAddr>,
}

async fn run(
    st: Arc<AppState>,
    org: OrgContext<dyn Storage>,
    ws: String,
    who: Who,
    q: EventsParams,
    mut socket: WebSocket,
) {
    let Who {
        member_expires_us,
        user,
        device,
        expires_us,
        scope,
        admin,
        bearer,
        ip,
    } = who;
    let opened = Instant::now();
    let keepalive = Duration::from_secs(st.config.limits.keepalive_s.max(1));
    let dead_after = keepalive.mul_f64(2.5);
    let storage = org.storage.clone();
    let key = WsKey {
        org: org.org_id.clone(),
        ws: ws.clone(),
    };

    // One idle job per person, there from the first socket on.
    {
        let u = user.clone();
        let queued = blocking(&org.storage, move |s| sql(s).ensure_idle_away(&u)).await;
        if matches!(queued, Ok(true)) {
            st.jobs.wake_kind(&org.org_id, crate::store::KIND_IDLE_AWAY);
        }
    }

    // Register before reading the head: whatever commits after this point is
    // published to us.
    let head0 = {
        let w = ws.clone();
        match blocking(&storage, move |s| s.log_head(&w)).await {
            Ok(h) => h,
            Err(_) => return fail(socket).await,
        }
    };
    let mut reg = st.fanout.register_scoped(
        key.clone(),
        storage.clone(),
        user.clone(),
        device.clone(),
        scope.clone(),
        admin,
        head0,
    );
    let subject = Arc::new(Subject {
        st: st.clone(),
        org: org.clone(),
        ws: ws.clone(),
        user: user.clone(),
        device,
        hash: crate::auth::tokens::sha256_hex(&bearer),
        bearer,
        ip,
        unread: Default::default(),
        call: None,
    });
    let checks = Checks::new(
        subject.clone(),
        Schedule::new(st.config.events_recheck, opened, reg.id()),
    );
    if member_expires_us.is_some() {
        st.fanout.set_expiring(&key, reg.id());
    }
    if let Some(c) = q
        .connection
        .as_deref()
        .filter(|c| super::drafts::valid_connection(c))
    {
        st.fanout.set_connection(&key, reg.id(), c);
    }
    let (head, epoch) = {
        let w = ws.clone();
        match blocking(&storage, move |s| {
            Ok::<_, crate::store::StoreError>((s.log_head(&w)?, s.epoch()?))
        })
        .await
        {
            Ok(v) => v,
            Err(_) => return fail(socket).await,
        }
    };
    let mut out = Out {
        socket: &mut socket,
        write_timeout: dead_after,
        last_out: Instant::now(),
        checks,
        cut: false,
    };
    if !out
        .send(text(&ServerFrame::Hello {
            seq: head,
            epoch: epoch.clone(),
        }))
        .await
    {
        return;
    }

    // The highest `seq` this socket has handled.
    let mut last_seq = head;
    if let Some(after) = q.after {
        let (w, e) = (ws.clone(), q.epoch.clone());
        match blocking(&storage, move |s| {
            s.resume_decision(&w, after, e.as_deref())
        })
        .await
        {
            Ok(Resume::Ok) => {}
            Ok(Resume::Reset(reason)) => {
                let _ = out.send(text(&ServerFrame::Reset { reason })).await;
                let _ = out.send(close(1000)).await;
                return;
            }
            Err(_) => return,
        }
        last_seq = after;
        let page_size = st.config.replay_page.max(1);
        loop {
            let (w, u, cur, sc) = (ws.clone(), user.clone(), last_seq, scope.clone());
            let token = sc.is_some();
            let page = blocking(&storage, move |s| {
                let page = s.events_after(&w, &u, cur, page_size)?;
                // A token's socket is replayed what its scopes cover only.
                let mut frames = match &sc {
                    Some(sc) => {
                        let rows: Vec<_> = page
                            .events
                            .iter()
                            .filter(|r| crate::auth::scopes::hears(sc, &r.kind))
                            .cloned()
                            .collect();
                        s.frames(&w, &u, &rows)?
                    }
                    None => s.frames(&w, &u, &page.events)?,
                };
                if !admin {
                    sql(s).unscoped_policies(&w, &u, token, &mut frames)?;
                }
                Ok::<_, crate::store::StoreError>((page.last_seq, page.has_more, frames))
            })
            .await;
            let Ok((page_last, has_more, mut frames)) = page else {
                return;
            };
            for f in &mut frames {
                if let protocol::Event::CallStarted { call }
                | protocol::Event::CallUpdated { call } = &mut f.event
                {
                    call.roster = st.e2ee.roster(&org.org_id, &call.id);
                }
            }
            for f in frames {
                if !out.queued(text(&ServerFrame::Event(f))).await {
                    return;
                }
            }
            last_seq = last_seq.max(page_last);
            if !has_more {
                break;
            }
        }
    }

    live(
        &mut out,
        &mut reg,
        last_seq,
        keepalive,
        dead_after,
        &subject,
        (expires_us, member_expires_us),
    )
    .await;
}

async fn fail(mut socket: WebSocket) {
    let _ = socket.send(close(1011)).await;
}

/// Ends the socket with `code` after the frames already queued for it when
/// the close was requested: a close asked for after a commit must not
/// overtake the events of that commit (a client learns its grant or session
/// ended before it is cut). The hub stops queueing for the socket the moment
/// the close is requested (even while this task is still writing), so a frame
/// delivered after the request is never sent. A slow consumer (`4008`, a full
/// queue) is cut at once.
///
/// The flush and the close frame share one write timeout, counted from when
/// this task sees the request: the socket is dropped at most `write_timeout`
/// after that, whatever the peer does. A write already in progress when the
/// request is made is bounded by its own `write_timeout`, and only frames
/// queued before the request follow it. The regular check goes on meanwhile
/// and cuts all of it short when access ended. A write that fails or times
/// out ends the flush; the close frame is still tried within what is left of
/// that deadline, and nothing more is attempted.
async fn flush_then_close(out: &mut Out<'_>, reg: &mut Registration, mut last_seq: u64, code: u16) {
    reg.stop_intake();
    let budget = out.write_timeout;
    let flush = code != protocol::CLOSE_SLOW_CONSUMER;
    let work = async {
        if flush {
            while let Ok(item) = reg.rx.try_recv() {
                if let Some(seq) = item.seq {
                    if seq <= last_seq {
                        continue;
                    }
                    last_seq = seq;
                }
                if !out.queued(Message::Text(item.frame)).await {
                    break;
                }
            }
        }
        let _ = out.send(close(code)).await;
    };
    let _ = tokio::time::timeout(budget, work).await;
}

#[allow(clippy::too_many_arguments)]
async fn live(
    out: &mut Out<'_>,
    reg: &mut Registration,
    mut last_seq: u64,
    keepalive: Duration,
    dead_after: Duration,
    ctx: &Subject,
    (expires_us, member_expires_us): (Option<u64>, Option<u64>),
) {
    let mut clock_moved = ctx.st.auth.clock_watch();
    let mut frame_bucket =
        crate::ratelimit::LocalBucket::new(ctx.st.limiter.config().socket, ctx.st.clock.now_us());
    let mut last_in = Instant::now();
    let mut pinged = false;
    // When this socket last made the server write its device's activity.
    let mut active_written: Option<u64> = None;
    let mut hold_epoch = crate::store::hold_epoch(&ctx.org.org_id);
    loop {
        let requested = *reg.close.borrow();
        if let Some(code) = requested {
            flush_then_close(out, reg, last_seq, code).await;
            return;
        }
        // The token's expiry is one more deadline of this socket (no tick).
        let now = ctx.st.clock.now_us();
        if member_expires_us.is_some_and(|e| e <= now) {
            let _ = out.send(close(protocol::CLOSE_TOKEN_REVOKED)).await;
            return;
        }
        let until_expiry = match expires_us {
            Some(e) => {
                if e <= now {
                    let _ = out.send(close(protocol::CLOSE_TOKEN_EXPIRED)).await;
                    return;
                }
                Some(Duration::from_micros(e - now))
            }
            None => None,
        };
        let until_expiry = match (until_expiry, member_expires_us) {
            (a, Some(e)) => {
                let m = Duration::from_micros(e - now);
                Some(a.map_or(m, |a| a.min(m)))
            }
            (a, None) => a,
        };
        // Looked at here and not in the `select!`, where a busy socket would
        // never get to it.
        out.checks.start();
        // One deadline: the ping after a silent period, then the cut-off.
        let deadline = if pinged {
            last_in + dead_after
        } else {
            super::recheck::ping_at(last_in.max(out.last_out), keepalive)
        };
        // The next check shares the timer.
        let wake = out.checks.wake().map_or(deadline, |at| at.min(deadline));
        tokio::select! {
            biased;
            _ = reg.close.changed() => {}
            _ = clock_moved.changed() => {}
            _ = async { tokio::time::sleep(until_expiry.unwrap_or_default()).await },
                if until_expiry.is_some() => {}
            code = out.checks.answer(), if out.checks.running() => {
                if let Some(code) = code {
                    out.cut(code).await;
                    return;
                }
            }
            item = reg.rx.recv(), if out.checks.held_until().is_none() => {
                let Some(item) = item else { return };
                if let Some(seq) = item.seq {
                    if seq <= last_seq { continue; }
                    last_seq = seq;
                }
                if !out.queued(Message::Text(item.frame)).await { return; }
            }
            msg = out.socket.recv() => {
                let Some(Ok(msg)) = msg else { return };
                last_in = Instant::now();
                pinged = false;
                match msg {
                    Message::Text(t) => {
                        // Frames from the client are limited per socket.
                        if ctx.st.limiter.config().enabled
                            && !frame_bucket.take(ctx.st.clock.now_us())
                        {
                            let _ = out.send(close(1008)).await;
                            return;
                        }
                        match serde_json::from_str::<ClientFrame>(t.as_str()) {
                            Ok(ClientFrame::Ping {}) => {
                                if !out.send(text(&ServerFrame::Pong)).await {
                                    return;
                                }
                            }
                            Ok(ClientFrame::Active {}) => {
                                // At most one write per 30 seconds; the rest
                                // are ignored without touching the database.
                                let now = ctx.st.clock.now_us();
                                // A push was held since the last report: the
                                // store decides, whatever the window.
                                let epoch = crate::store::hold_epoch(&ctx.org.org_id);
                                if !ctx.device.is_empty()
                                    && (epoch != hold_epoch
                                        || active_written.is_none_or(|w| {
                                            w + crate::store::ACTIVE_GRAIN_US <= now
                                        }))
                                {
                                    hold_epoch = epoch;
                                    let (d, u) = (ctx.device.clone(), ctx.user.clone());
                                    let wrote = blocking(&ctx.org.storage, move |s| {
                                        sql(s).touch_device_active(&d, &u)
                                    })
                                    .await;
                                    // The window runs from a write; a report the
                                    // store did not need leaves it as it was.
                                    if matches!(wrote, Ok(true)) {
                                        active_written = Some(now);
                                        // The idle job moved; the person is back.
                                        ctx.st.jobs.wake_kind(
                                            &ctx.org.org_id,
                                            crate::store::KIND_IDLE_AWAY,
                                        );
                                        ctx.st.people.presence.idle_changed(
                                            &ctx.org.org_id,
                                            &ctx.user,
                                            false,
                                        );
                                    }
                                }
                            }
                            Ok(ClientFrame::PresenceSubscribe { users }) => {
                                crate::services::people::subscribe(
                                    &ctx.st, &ctx.org, &ctx.ws, reg.id(), users,
                                )
                                .await;
                            }
                            _ => {}
                        }
                    }
                    Message::Close(_) => return,
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(wake) => {
                if Instant::now() < deadline { continue; }
                if pinged { return; }
                pinged = true;
                if !out.send(Message::Ping(Default::default())).await { return; }
            }
        }
    }
}
