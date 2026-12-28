//! Call guest links and their guests (spec 8.6.7, protocol 9.5.2). Members
//! create links, admit or remove guests; a guest presents a code, gets a
//! secret and holds one small server-pushed socket while it waits. Media
//! travels through the relay, never through here.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use parla_server_ext::{MediaJoinRequest, MediaServer};
use protocol::{
    CallGuestFrame, CallGuestHello, CallGuestInbound, CallGuestLink, CallGuestParticipant,
    CallGuestSession, CreateCallGuestLink, CreatedCallGuestLink, ErrorCode, MediaLimits,
    MediaTransport, Page, StartCallGuest,
};
use serde_json::json;

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, OptJson, OrgOnly, P};
use super::pages::ClientAddr;
use crate::ratelimit::{Class, LocalBucket, Tier};
use crate::state::AppState;
use crate::store::{self, CreatedLink, GuestName, RoleChange, sql};

/// How long a guest socket has to send its secret.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// Requests one address may make against guest entry in ten minutes.
const ENTRY_BURST: u32 = 60;
const ENTRY_PER_S: f64 = 0.1;
/// Guest socket handshakes one address may make in ten minutes.
const SOCKET_BURST: u32 = 30;
const SOCKET_PER_S: f64 = 0.05;
/// Uses one link may serve in ten minutes (its own cap is ten in total).
const LINK_BURST: u32 = 30;
const LINK_PER_S: f64 = 0.05;
/// The largest message and frame a guest socket takes, before and after its
/// hello: a key package (4 KiB decoded, under 5.5 KiB in base64url) in its
/// JSON.
const MAX_GUEST_FRAME: usize = 8 * 1024;
/// Frames a guest may send after its hello: a burst of ten, then one every
/// two seconds; over it the socket closes with `1008`.
const GUEST_FRAME_BURST: u32 = 10;
const GUEST_FRAMES_PER_S: f64 = 0.5;
/// Key packages a guest may send per call: five a minute (D 6.4); the sixth
/// closes the socket with `1008`.
const GUEST_KP_BURST: u32 = 5;
const GUEST_KP_PER_S: f64 = 5.0 / 60.0;

fn require_relay(st: &AppState) -> ApiResult<Arc<crate::media::Relay>> {
    st.features.relay().ok_or_else(ApiError::unsupported)
}

/// Links and guest entry need the join page too: a server built without it
/// has no guest links (S 8.6.10).
fn require_guests(st: &AppState) -> ApiResult<()> {
    crate::guest_page::available(st)
        .map(|_| ())
        .ok_or_else(ApiError::unsupported)
}

pub(super) fn limited(detail: serde_json::Value) -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        "Too many requests; wait and try again.",
    )
    .with_detail(detail)
}

pub(super) fn take(
    st: &AppState,
    kind: &str,
    subject: &str,
    burst: u32,
    per_s: f64,
) -> ApiResult<()> {
    let key = st.limiter.key(kind, Class::Write, subject);
    st.limiter
        .take(
            key,
            Class::Write,
            Tier::new(burst, per_s),
            st.clock.now_us(),
        )
        .map_err(|l| limited(json!({ "retry_after_s": l.retry_after_s })))
}

fn url_of(st: &AppState, org: &str, code: &str) -> String {
    format!("{}/call/{code}", st.public_url(org).trim_end_matches('/'))
}

// ------------------------------------------------------------ member routes

/// `POST /v1/workspaces/{w}/calls/{id}/guest-links`.
pub async fn create_link(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    OptJson(body): OptJson<CreateCallGuestLink>,
) -> ApiResult<(StatusCode, Json<CreatedCallGuestLink>)> {
    require_guests(&st)?;
    auth.require_write()?;
    let (u, call) = (auth.user().to_owned(), id.clone());
    let opts = store::LinkOptions {
        max_uses: body.max_uses,
        lobby: body.lobby,
    };
    let lim = super::webinars::limits(&st);
    let made: CreatedLink = st
        .commit(&auth.org, move |s| {
            sql(s).create_call_guest_link(&w, &u, &call, opts, lim)
        })
        .await?
        .value;
    Ok((
        StatusCode::CREATED,
        Json(CreatedCallGuestLink {
            id: made.id,
            url: url_of(&st, &auth.org.org_id, &made.code),
            expires: made.expires,
            max_uses: made.max_uses,
        }),
    ))
}

/// `GET /v1/workspaces/{w}/calls/{id}/guest-links`.
pub async fn list_links(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Page<CallGuestLink>>> {
    require_guests(&st)?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).call_guest_links(&w, &u, &id))
        .await?;
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

/// `DELETE /v1/workspaces/{w}/calls/{id}/guest-links/{link}`.
pub async fn revoke_link(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, link)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require_guests(&st)?;
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).revoke_call_guest_link(&w, &u, &id, &link)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The people a guest may see, for the frames sent to guest sockets.
async fn people(
    st: &AppState,
    org: &crate::http::extract::Org,
    call: &str,
) -> Vec<CallGuestParticipant> {
    let c = call.to_owned();
    let names: Vec<GuestName> = st
        .read(org, move |s| sql(s).call_guest_participants(&c))
        .await
        .unwrap_or_default();
    names
        .into_iter()
        .map(|n| CallGuestParticipant {
            user: n.user,
            display_name: n.display_name,
            guest: n.guest,
        })
        .collect()
}

fn participants_frame(call: &str, participants: Vec<CallGuestParticipant>) -> serde_json::Value {
    crate::guests::frame(&CallGuestFrame::Participants {
        call: call.to_owned(),
        participants,
    })
}

/// `POST /v1/workspaces/{w}/calls/{id}/guests/{g}/admit`.
pub async fn admit(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, guest)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require_relay(&st)?;
    auth.require_write()?;
    let (actor, call) = (auth.user().to_owned(), id.clone());
    let (g, admit_ws) = (guest.clone(), w.clone());
    let lim = super::webinars::limits(&st);
    st.commit(&auth.org, move |s| {
        sql(s).admit_call_guest(&admit_ws, &actor, &call, &g, lim)
    })
    .await?;
    // Tickets for the guest's media, as for a member join but for
    // `guest:<id>`; the screen right follows the workspace setting.
    let screen = super::webinars::guest_screen(&st, &auth.org, &w).await;
    send_admitted(&st, &auth, &w, &id, &guest, screen).await;
    // The guest joins the call's MLS group with its waiting key package, and
    // the members are told the roster grew (design D 6.3).
    st.settle_group(&auth.org, &id).await;
    if let Some(admitted) = st.e2ee.admit_guest(&auth.org.org_id, &id, &guest) {
        if let Some(kp) = admitted.key_package {
            let who = format!("guest:{guest}");
            let identity_key = admitted
                .identity
                .clone()
                .filter(|_| st.e2ee.is_attendee(&auth.org.org_id, &id, &who));
            st.fanout.send_to_devices(
                &crate::realtime::WsKey {
                    org: auth.org.org_id.clone(),
                    ws: w.clone(),
                },
                &admitted.devices,
                &protocol::Ephemeral::CallE2eeKeyPackage {
                    call: id.clone(),
                    device: who.clone(),
                    user: who,
                    key_package: crate::e2ee::b64(&kp),
                    identity_key,
                },
            );
        }
        if !st
            .e2ee
            .is_attendee(&auth.org.org_id, &id, &format!("guest:{guest}"))
        {
            let call = id.clone();
            st.commit(&auth.org, move |s| sql(s).touch_call(&call))
                .await?;
        }
    }
    let list = people(&st, &auth.org, &id).await;
    st.guests
        .send_to_call(&auth.org.org_id, &id, participants_frame(&id, list));
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the guest an `admitted` frame, and then follows the role it said:
/// the role may have changed after it was read. The check has its own task, so
/// a client that hangs up, or a later step that fails, does not skip it.
pub(super) async fn send_admitted(
    st: &Arc<AppState>,
    auth: &Authed,
    w: &str,
    call: &str,
    guest: &str,
    screen: bool,
) {
    let Some(frame) = tickets(st, &auth.org, call, guest, screen).await else {
        return;
    };
    st.guests
        .admitted(&auth.org.org_id, call, guest, crate::guests::frame(&frame));
    let CallGuestFrame::Admitted {
        role: Some(role), ..
    } = frame
    else {
        return;
    };
    let told = RoleChange {
        workspace: w.to_owned(),
        conversation: String::new(),
        call: call.to_owned(),
        user: format!("guest:{guest}"),
        role,
        by: auth.user().to_owned(),
    };
    let (st, org) = (st.clone(), auth.org.clone());
    tokio::spawn(async move { super::webinars::follow_role(&st, &org, told).await });
}

/// The admitted frame: relay tickets for `guest:<id>`, with the rights of
/// the guest's role (a webinar attendee sends nothing, P 9.5.5).
async fn tickets(
    st: &AppState,
    ctx: &crate::http::extract::Org,
    call: &str,
    guest: &str,
    screen: bool,
) -> Option<CallGuestFrame> {
    let relay = st.features.relay()?;
    let org = ctx.org_id.as_str();
    let user = format!("guest:{guest}");
    let (c, u) = (call.to_owned(), user.clone());
    let (role, qa) = st
        .read(ctx, move |s| {
            Ok((sql(s).call_role_of(&c, &u)?, sql(s).call_webinar_qa(&c)?))
        })
        .await
        .ok()?;
    let webinar = qa.is_some();
    let base = st.public_url(org);
    let access = relay
        .join_media(MediaJoinRequest {
            org,
            room: call,
            user: &user,
            device: &user,
            base: &base,
            rights: super::webinars::rights(&role, screen),
        })
        .await
        .ok()
        .flatten()?;
    Some(CallGuestFrame::Admitted {
        call: call.to_owned(),
        guest: guest.to_owned(),
        transports: access
            .transports
            .into_iter()
            .map(|t| MediaTransport {
                kind: t.kind,
                url: t.url,
                ticket: t.ticket,
            })
            .collect(),
        limits: Some(MediaLimits {
            max_bitrate_kbps: access.limits.max_bitrate_kbps,
            video: access.limits.video,
            screen: access.limits.screen,
        }),
        expires: access.expires_us,
        e2ee: st.e2ee.group(org, call),
        role: webinar.then_some(role),
        qa,
    })
}

/// `POST /v1/workspaces/{w}/calls/{id}/guests/{g}/deny`.
pub async fn deny(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, guest)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require_relay(&st)?;
    auth.require_write()?;
    let (actor, call) = (auth.user().to_owned(), id.clone());
    let g = guest.clone();
    st.commit(&auth.org, move |s| {
        sql(s).deny_call_guest(&w, &actor, &call, &g)
    })
    .await?;
    st.e2ee.remove_guest(&auth.org.org_id, &id, &guest);
    st.guests.denied(&auth.org.org_id, &id, &guest);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/workspaces/{w}/calls/{id}/guests/{g}`.
pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, guest)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require_relay(&st)?;
    auth.require_write()?;
    // In a task of its own: a client that hangs up drops this handler, and
    // the guest's socket must still close.
    let done = tokio::spawn(async move {
        let (actor, call, g) = (auth.user().to_owned(), id.clone(), guest.clone());
        // The commit itself ends their media.
        st.commit(&auth.org, move |s| {
            sql(s).remove_call_guest(&w, &actor, &call, &g)
        })
        .await?;
        st.e2ee.remove_guest(&auth.org.org_id, &id, &guest);
        st.guests.removed(&auth.org.org_id, &id, &guest);
        let list = people(&st, &auth.org, &id).await;
        st.guests
            .send_to_call(&auth.org.org_id, &id, participants_frame(&id, list));
        let call = id.clone();
        st.commit(&auth.org, move |s| sql(s).touch_call(&call))
            .await?;
        Ok::<_, ApiError>(StatusCode::NO_CONTENT)
    });
    match done.await {
        Ok(r) => r,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

// ------------------------------------------------------------- guest routes

/// `POST /v1/call-guests/{code}` with no account: pick a name, wait.
pub async fn start_guest(
    State(st): State<Arc<AppState>>,
    org_only: OrgOnly,
    addr: ClientAddr,
    P(code): P<String>,
    OptJson(body): OptJson<StartCallGuest>,
) -> ApiResult<(StatusCode, Json<CallGuestSession>)> {
    require_guests(&st)?;
    let now = st.clock.now_us();
    let addr = addr.0;
    if let Some(secs) = st.guests.locked(&org_only.0.org_id, &addr, now) {
        return Err(limited(json!({ "retry_after_s": secs })));
    }
    let org = org_only.0.org_id.clone();
    take(
        &st,
        "call-guest-entry",
        &format!("{org}\u{0}{addr}"),
        ENTRY_BURST,
        ENTRY_PER_S,
    )?;
    let display_name = body.display_name.trim().to_owned();
    if display_name.is_empty()
        || display_name.chars().count() > store::MAX_NAME_CHARS
        || display_name.chars().any(char::is_control)
    {
        return Err(ApiError::field(
            "display_name",
            "a guest name is 1 to 80 characters",
        ));
    }
    let hash = crate::auth::tokens::sha256_hex(&code);
    // A code the store does not know is one failed guess: the answer is the
    // same 404 whether it never existed, expired or was revoked, and the
    // hash comparison is constant time.
    let link = {
        let h = hash.clone();
        st.read(&org_only.0, move |s| sql(s).call_guest_link_id(&h))
            .await?
    };
    let Some(link) = link else {
        if let Some(secs) = st.guests.failed(&org, &addr, now) {
            return Err(limited(json!({ "retry_after_s": secs })));
        }
        return Err(ApiError::not_found("guest link"));
    };
    st.guests.cleared(&org, &addr, now);
    // Per link as well as per address: a shared code cannot be hammered.
    take(
        &st,
        "call-guest-link",
        &format!("{org}\u{0}{link}"),
        LINK_BURST,
        LINK_PER_S,
    )?;
    let h = hash.clone();
    let name = display_name.clone();
    let lim = super::webinars::limits(&st);
    let join = st
        .commit(&org_only.0, move |s| {
            sql(s).create_call_guest(&h, &name, lim)
        })
        .await?
        .value;
    Ok((
        StatusCode::CREATED,
        Json(CallGuestSession {
            guest_id: join.guest_id,
            guest_secret: join.guest_secret,
        }),
    ))
}

/// `GET /v1/call-guests/socket`: the guest's one small pushed socket.
pub async fn guest_socket(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    addr: ClientAddr,
    upgrade: WebSocketUpgrade,
) -> Response {
    if let Err(e) = require_guests(&st) {
        return e.into_response();
    }
    if let Err(e) = take(
        &st,
        "call-guest-socket",
        &format!("{}\u{0}{}", org.org_id, addr.0),
        SOCKET_BURST,
        SOCKET_PER_S,
    ) {
        return e.into_response();
    }
    let org = org.org_id.clone();
    super::small_buffers(
        upgrade
            .max_message_size(MAX_GUEST_FRAME)
            .max_frame_size(MAX_GUEST_FRAME),
    )
    .on_upgrade(move |socket| serve(st, org, socket))
}

/// Reads the hello, then pushes frames until the socket or the call ends.
async fn serve(st: Arc<AppState>, org: String, mut socket: WebSocket) {
    let hello = match tokio::time::timeout(HELLO_WAIT, socket.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<CallGuestHello>(t.as_str()).ok(),
        Ok(Some(Ok(Message::Binary(b)))) => serde_json::from_slice::<CallGuestHello>(&b).ok(),
        _ => None,
    };
    let Some(hello) = hello else {
        close(&mut socket, 4003).await;
        return;
    };
    let hash = crate::auth::tokens::sha256_hex(&hello.guest_secret);
    let row = match st.resolver.resolve_id(&org) {
        Some(ctx) => st
            .read(&ctx, move |s| sql(s).call_guest_by_secret(&hash))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let Some(row) = row else {
        close(&mut socket, 4003).await;
        return;
    };
    let Some(mut mine) = st.guests.register(&org, &row.workspace, &row.call, &row.id) else {
        close(&mut socket, 4021).await;
        return;
    };
    // The state is read again after registering, so a decision that lands
    // now is either seen here or pushed to the socket; a decision that
    // already landed is the one this socket acts on.
    let state = match st.resolver.resolve_id(&org) {
        Some(ctx) => {
            let (g, c) = (row.id.clone(), row.call.clone());
            st.read(&ctx, move |s| sql(s).call_guest_state(&g, &c))
                .await
                .ok()
                .flatten()
        }
        None => None,
    }
    .unwrap_or_else(|| "ended".to_owned());
    match state.as_str() {
        "waiting" => {
            send(
                &mut socket,
                crate::guests::frame(&CallGuestFrame::Waiting {
                    call: row.call.clone(),
                    guest: row.id.clone(),
                    display_name: row.display_name.clone(),
                }),
            )
            .await;
        }
        "admitted" => {
            let frame = match st.resolver.resolve_id(&org) {
                Some(ctx) => {
                    let screen = super::webinars::guest_screen(&st, &ctx, &row.workspace).await;
                    tickets(&st, &ctx, &row.call, &row.id, screen).await
                }
                None => None,
            };
            if let Some(frame) = frame {
                send(&mut socket, crate::guests::frame(&frame)).await;
            }
        }
        "denied" => {
            send(
                &mut socket,
                crate::guests::frame(&CallGuestFrame::Denied {
                    call: row.call.clone(),
                    guest: row.id.clone(),
                }),
            )
            .await;
            close(&mut socket, 4003).await;
            st.guests.unregister(&org, &row.call, &row.id, mine.token);
            return;
        }
        "removed" | "left" => {
            send(
                &mut socket,
                crate::guests::frame(&CallGuestFrame::Removed {
                    call: row.call.clone(),
                    guest: row.id.clone(),
                }),
            )
            .await;
            close(&mut socket, 4023).await;
            st.guests.unregister(&org, &row.call, &row.id, mine.token);
            return;
        }
        "ended" => {
            send(
                &mut socket,
                crate::guests::frame(&CallGuestFrame::Ended {
                    call: row.call.clone(),
                    guest: row.id.clone(),
                }),
            )
            .await;
            close(&mut socket, 4023).await;
            st.guests.unregister(&org, &row.call, &row.id, mine.token);
            return;
        }
        _ => {
            close(&mut socket, 4003).await;
            st.guests.unregister(&org, &row.call, &row.id, mine.token);
            return;
        }
    }
    // The people in the call, names only.
    let names = names(&st, &org, &row.call).await;
    send(
        &mut socket,
        crate::guests::frame(&CallGuestFrame::Participants {
            call: row.call.clone(),
            participants: names,
        }),
    )
    .await;
    // A webinar's guest learns the audience's size at once; later changes
    // come throttled (P 9.5.5).
    if let Some(ctx) = st.resolver.resolve_id(&org) {
        let c = row.call.clone();
        if let Ok(Some(n)) = st
            .read(&ctx, move |s| sql(s).call_audience_notice(&c))
            .await
        {
            send(
                &mut socket,
                crate::guests::frame(&CallGuestFrame::Audience {
                    call: row.call.clone(),
                    attendees: n.attendees,
                }),
            )
            .await;
        }
    }
    let mut frames_in = LocalBucket::new(
        Tier::new(GUEST_FRAME_BURST, GUEST_FRAMES_PER_S),
        st.clock.now_us(),
    );
    loop {
        tokio::select! {
            biased;
            changed = mine.close.changed() => {
                if changed.is_err() {
                    break;
                }
                // What was queued (a removal, an end) goes out first.
                while let Ok(f) = mine.frames.try_recv() {
                    if !send(&mut socket, f).await {
                        break;
                    }
                }
                let code = *mine.close.borrow();
                if let Some(code) = code {
                    close(&mut socket, code).await;
                }
                break;
            }
            f = mine.frames.recv() => match f {
                Some(f) => {
                    if !send(&mut socket, f).await {
                        break;
                    }
                }
                None => break,
            },
            m = socket.recv() => {
                let text = match m {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => None,
                    Some(Ok(Message::Text(t))) => Some(t.as_str().to_owned()),
                    Some(Ok(Message::Binary(b))) => std::str::from_utf8(&b).ok().map(str::to_owned),
                };
                // Every frame counts, pings too: a guest sends a few key
                // packages and nothing else.
                if !frames_in.take(st.clock.now_us()) {
                    close(&mut socket, 1008).await;
                    break;
                }
                if let Some(t) = text
                    && let Err(code) = guest_message(&st, &org, &row, &t).await
                {
                    close(&mut socket, code).await;
                    break;
                }
            }
        }
    }
    st.guests.unregister(&org, &row.call, &row.id, mine.token);
}

/// One frame a guest sends after its hello: its per-call key package
/// (P§9.5.3). `Err(code)` closes the socket with that code: `1008` over the
/// key package limit, `4003` for a package that is not the guest's.
async fn guest_message(
    st: &Arc<AppState>,
    org: &str,
    row: &crate::store::GuestRow,
    text: &str,
) -> Result<(), u16> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Ok(());
    };
    if matches!(
        v["type"].as_str(),
        Some("hand" | "question" | "vote" | "reaction")
    ) {
        // A webinar's audience frames (P 9.5.5): malformed closes with 1008.
        let Ok(f) = serde_json::from_value::<CallGuestInbound>(v) else {
            return Err(1008);
        };
        return webinar_message(st, org, row, f).await;
    }
    if v["type"] != "key_package" {
        // A guest sends nothing else; unknown frames are ignored (and
        // counted by the socket's frame limit).
        return Ok(());
    }
    // Five a minute per guest and call (D 6.4), counted before any decoding
    // or database read; over it the socket closes.
    let key = st.limiter.key(
        "call-e2ee-key-package",
        Class::Write,
        &format!("{org}\u{0}{}\u{0}{}", row.call, row.id),
    );
    if st
        .limiter
        .take(
            key,
            Class::Write,
            Tier::new(GUEST_KP_BURST, GUEST_KP_PER_S),
            st.clock.now_us(),
        )
        .is_err()
    {
        return Err(1008);
    }
    let Some(encoded) = v["key_package"].as_str() else {
        return Err(4003);
    };
    let Some(raw) = crate::e2ee::unb64(encoded) else {
        return Err(4003);
    };
    if raw.len() > crate::e2ee::MAX_KEY_PACKAGE {
        return Err(4003);
    }
    let Some(parsed) = crate::e2ee::parse_key_package(&raw) else {
        return Err(4003);
    };
    let who = format!("guest:{}", row.id);
    if parsed.identity != who.as_bytes() {
        return Err(4003);
    }
    let identity = crate::e2ee::b64(&parsed.signature_key);
    let Some(ctx) = st.resolver.resolve_id(org) else {
        return Ok(());
    };
    let (g, c) = (row.id.clone(), row.call.clone());
    let admitted = st
        .read(&ctx, move |s| sql(s).call_guest_state(&g, &c))
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("admitted");
    if admitted {
        st.settle_group(&ctx, &row.call).await;
    }
    match st
        .e2ee
        .guest_key_package(org, &row.call, &row.id, raw, identity, admitted)
    {
        Ok(Some(pkg)) => {
            let who = format!("guest:{}", row.id);
            st.fanout.send_to_devices(
                &crate::realtime::WsKey {
                    org: org.to_owned(),
                    ws: row.workspace.clone(),
                },
                &pkg.devices,
                &protocol::Ephemeral::CallE2eeKeyPackage {
                    call: row.call.clone(),
                    device: who.clone(),
                    identity_key: pkg
                        .identity
                        .clone()
                        .filter(|_| st.e2ee.is_attendee(org, &row.call, &who)),
                    user: who.clone(),
                    key_package: crate::e2ee::b64(&pkg.key_package),
                },
            );
            if !st.e2ee.is_attendee(org, &row.call, &who) {
                let call = row.call.clone();
                let _ = st.commit(&ctx, move |s| sql(s).touch_call(&call)).await;
            }
            Ok(())
        }
        // Waiting: kept until a member admits it or the guest's wait is up.
        Ok(None) => Ok(()),
        // No group, or a malformed one, is the guest's call being misused.
        Err(_) => Err(4003),
    }
}

/// A hand, question, vote or reaction from an admitted guest, under the
/// rules and limits of the member routes. A refusal drops the frame; only a
/// malformed one closes the socket.
async fn webinar_message(
    st: &Arc<AppState>,
    org: &str,
    row: &crate::store::GuestRow,
    f: CallGuestInbound,
) -> Result<(), u16> {
    let Some(ctx) = st.resolver.resolve_id(org) else {
        return Ok(());
    };
    let who = format!("guest:{}", row.id);
    let (g, c) = (row.id.clone(), row.call.clone());
    let admitted = st
        .read(&ctx, move |s| sql(s).call_guest_state(&g, &c))
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("admitted");
    if !admitted {
        return Ok(());
    }
    let call = row.call.clone();
    match f {
        CallGuestInbound::Hand { up } => {
            let (g, c) = (row.id.clone(), call.clone());
            if let Ok(r) = st
                .commit(&ctx, move |s| sql(s).call_guest_hand(&g, &c, up))
                .await
                && let Some(h) = r.value
                && h.changed
            {
                super::webinars::announce_hand(st, &ctx, &h.workspace, &call, &who, up).await;
            }
        }
        CallGuestInbound::Question { text, anonymous } => {
            if super::webinars::question_rate(st, org, &call, &who).is_err() {
                return Ok(());
            }
            let (u, c) = (who.clone(), call.clone());
            if let Ok(r) = st
                .commit(&ctx, move |s| {
                    sql(s).ask_call_question("", &u, &c, &text, anonymous)
                })
                .await
            {
                super::webinars::announce_question(st, org, &call, &r.value);
            }
        }
        CallGuestInbound::Vote { question, on } => {
            if super::webinars::vote_rate(st, org, &call, &who).is_err() {
                return Ok(());
            }
            let (u, c, q) = (who.clone(), call.clone(), question.clone());
            if let Ok(r) = st
                .commit(&ctx, move |s| sql(s).vote_call_question("", &u, &c, &q, on))
                .await
                && let Some(ws) = r.value
            {
                st.webinars.vote(org, &ws, &call, &question);
            }
        }
        CallGuestInbound::Reaction { emoji } => {
            let emoji = emoji.trim().to_owned();
            let n = emoji.chars().count();
            if n == 0 || n > store::MAX_REACTION_CHARS || emoji.chars().any(char::is_control) {
                return Err(1008);
            }
            if super::commands::take(
                st,
                org,
                "call-reaction",
                &format!("{call}\u{0}{who}"),
                super::calls::REACTION_BURST,
                super::calls::REACTION_PER_S,
            )
            .is_err()
            {
                return Ok(());
            }
            let c = call.clone();
            let Ok(Some((ws, _, people))) = st.read(&ctx, move |s| sql(s).call_people(&c)).await
            else {
                return Ok(());
            };
            if people.audience.contains(&who) {
                st.webinars.reaction(org, &ws, &call, &emoji);
            } else {
                st.bus.publish(crate::realtime::BusMessage::Ephemeral {
                    key: crate::realtime::WsKey {
                        org: org.to_owned(),
                        ws,
                    },
                    audience: people
                        .all()
                        .filter(|u| !u.starts_with("guest:"))
                        .cloned()
                        .collect(),
                    exclude: None,
                    event: protocol::CallReaction {
                        call,
                        user: who,
                        emoji,
                        ts: st.clock.now_us(),
                    }
                    .into_ephemeral(),
                });
            }
        }
        CallGuestInbound::KeyPackage { .. } => {}
    }
    Ok(())
}

async fn names(st: &AppState, org: &str, call: &str) -> Vec<CallGuestParticipant> {
    let Some(ctx) = st.resolver.resolve_id(org) else {
        return vec![];
    };
    let call = call.to_owned();
    let rows: Vec<GuestName> = st
        .read(&ctx, move |s| sql(s).call_guest_participants(&call))
        .await
        .unwrap_or_default();
    rows.into_iter()
        .map(|n| CallGuestParticipant {
            user: n.user,
            display_name: n.display_name,
            guest: n.guest,
        })
        .collect()
}

async fn send(socket: &mut WebSocket, frame: serde_json::Value) -> bool {
    socket
        .send(Message::Text(frame.to_string().into()))
        .await
        .is_ok()
}

async fn close(socket: &mut WebSocket, code: u16) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: "".into(),
        })))
        .await;
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/call-guests/socket", get(guest_socket))
        .route("/v1/call-guests/{code}", post(start_guest))
        .route(
            "/v1/workspaces/{w}/calls/{id}/guest-links",
            get(list_links).post(create_link),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/guest-links/{link}",
            delete(revoke_link),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/guests/{g}/admit",
            post(admit),
        )
        .route("/v1/workspaces/{w}/calls/{id}/guests/{g}/deny", post(deny))
        .route("/v1/workspaces/{w}/calls/{id}/guests/{g}", delete(remove))
}
