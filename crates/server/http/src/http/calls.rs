//! Calls (protocol 9.5): signalling routes. Media never passes through here;
//! a join answer carries a credential for the configured media server.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post, put};
use parla_server_ext::MediaJoinRequest;
use protocol::{
    Call, CallE2ee, CallE2eeCommit, CallE2eeCommits, CallE2eeGroup, CallE2eeJoin,
    CallE2eeKeyPackage, CallJoinRequest, CallReaction, CallStateEvent, Ephemeral, ErrorCode, Join,
    MediaTransport, Page, PostCallReaction, PutCallState, StartCall, StartCallResponse,
};
use serde::Deserialize;
use serde_json::json;

use super::commands::take;
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, P, Q, bearer};
use super::recheck::call_media;
use crate::e2ee::{self, Error as E2eeError};
use crate::realtime::{BusMessage, WsKey};
use crate::state::AppState;
use crate::store::{CallJoin, MAX_REACTION_CHARS, sql};

/// Reactions one person may send in one call: five at once, one back every
/// two seconds (five per ten seconds).
pub const REACTION_BURST: u32 = 5;
pub const REACTION_PER_S: f64 = 0.5;

/// `422 unsupported` unless a media server is configured.
fn require_calls(st: &AppState) -> ApiResult<()> {
    if st.features.media().enabled() {
        Ok(())
    } else {
        Err(ApiError::unsupported())
    }
}

/// The HTTP face of a key distribution refusal (D 6.2).
fn e2ee_err(e: E2eeError) -> ApiError {
    match e {
        E2eeError::Unsettled => ApiError::new(
            ErrorCode::Unavailable,
            "Who is on the stage of the call is not known right now; try again.",
        ),
        E2eeError::UnknownSuite => {
            ApiError::field("suite", "this server takes only mls1-0x0001+sframe-0x0004")
        }
        E2eeError::NoGroup => {
            ApiError::new(ErrorCode::Conflict, "The call has no encrypted group yet.")
        }
        E2eeError::NotMember => ApiError::new(
            ErrorCode::Forbidden,
            "Only a device in the call's group may do that.",
        ),
        E2eeError::BadGroupId => {
            ApiError::field("group_id", "a group id is sixteen bytes, base64url")
        }
        E2eeError::BadMessage(field) => {
            ApiError::field(field, "the MLS message is malformed or for another group")
        }
        E2eeError::Moved(epoch) => {
            ApiError::new(ErrorCode::Conflict, "The group's epoch moved on.")
                .with_detail(json!({ "epoch": epoch }))
        }
        E2eeError::TooOld => ApiError::new(
            ErrorCode::Gone,
            "Those commits are older than the ones kept; join again with a new key package.",
        ),
        E2eeError::TooLarge(field) => {
            ApiError::new(ErrorCode::TooLarge, "The MLS object is too large.")
                .with_detail(json!({ "field": field }))
        }
        E2eeError::Full => ApiError::new(
            ErrorCode::Unavailable,
            "Too many encrypted calls are in flight.",
        ),
        E2eeError::RateLimited => ApiError::new(
            ErrorCode::RateLimited,
            "Too many requests; wait and try again.",
        )
        .with_detail(json!({ "retry_after_s": 1 })),
        E2eeError::Attendee => ApiError::new(
            ErrorCode::Forbidden,
            "Attendees of a webinar do not commit.",
        )
        .with_detail(json!({ "role": protocol::ROLE_ATTENDEE })),
    }
}

fn e2ee_take(st: &AppState, kind: &str, subject: &str, burst: u32, per_s: f64) -> ApiResult<()> {
    let key = st
        .limiter
        .key(kind, crate::ratelimit::Class::Write, subject);
    st.limiter
        .take(
            key,
            crate::ratelimit::Class::Write,
            crate::ratelimit::Tier::new(burst, per_s),
            st.clock.now_us(),
        )
        .map_err(|l| {
            ApiError::new(
                ErrorCode::RateLimited,
                "Too many requests; wait and try again.",
            )
            .with_detail(json!({ "retry_after_s": l.retry_after_s }))
        })
}

/// The member device's registered call identity key, if it has one.
async fn device_identity(st: &AppState, auth: &Authed) -> ApiResult<Option<String>> {
    let device = auth.principal.device_id.clone();
    let row = st
        .read(&auth.org, move |s| sql(s).get_device(&device))
        .await?;
    Ok(row.and_then(|d| d.call_identity))
}

/// Joins the call's group, creating it when the call has none, and tells the
/// call when its roster grew (D 6.2).
async fn join_group(
    st: &AppState,
    auth: &Authed,
    call: &str,
    req: &CallE2eeJoin,
) -> ApiResult<CallE2ee> {
    let device = auth.principal.device_id.clone();
    let user = auth.user().to_owned();
    let identity = device_identity(st, auth).await?;
    st.settle_group(&auth.org, call).await;
    let (group, added) = st
        .e2ee
        .join(&auth.org.org_id, call, &req.suite, &user, &device, identity)
        .map_err(e2ee_err)?;
    // An attendee's device is not on the Call's roster: no announcement
    // (P 9.5.5).
    if added && !st.e2ee.is_attendee(&auth.org.org_id, call, &user) {
        let id = call.to_owned();
        st.commit(&auth.org, move |s| sql(s).touch_call(&id))
            .await?;
    }
    Ok(group)
}

/// Mints the join credential for a user already in the call: the relay's
/// tickets when the built-in relay carries the media, else the external
/// media server's token. `(w, token)` is what the caller was let in with: the
/// relay's connections end when that access does.
async fn answer(
    st: &Arc<AppState>,
    auth: &Authed,
    (w, token): (&str, &str),
    mut j: CallJoin,
    e2ee: Option<CallE2eeJoin>,
) -> ApiResult<StartCallResponse> {
    let user = auth.user();
    let media = st.features.media();
    let unavailable =
        |_| ApiError::new(ErrorCode::Unavailable, "The media server is not available.");
    // Only a current participant of a call that has not ended gets tickets
    // (an attendee too, though the call does not list them).
    let live = j.call.ended.is_none() && j.in_call;
    let role = std::mem::take(&mut j.role);
    let mut group = None;
    if live {
        if let (Some(_), Some(req)) = (st.features.relay(), e2ee.as_ref()) {
            group = Some(join_group(st, auth, &j.call.id, req).await?);
        }
        let base = st.public_url(&auth.org.org_id);
        let access = media
            .join_media(MediaJoinRequest {
                org: &auth.org.org_id,
                room: &j.call.id,
                user,
                device: &auth.principal.device_id,
                base: &base,
                rights: super::webinars::rights(&role, true),
            })
            .await
            .map_err(unavailable)?;
        if let Some(a) = access {
            if let Some(relay) = st.features.relay() {
                for t in &a.transports {
                    relay.watch(&t.ticket, call_media(st, auth, w, token));
                }
            }
            j.call.roster = st.e2ee.roster(&auth.org.org_id, &j.call.id);
            return Ok(StartCallResponse {
                call: j.call,
                join: Join {
                    expires: a.expires_us,
                    transports: a
                        .transports
                        .into_iter()
                        .map(|t| MediaTransport {
                            kind: t.kind,
                            url: t.url,
                            ticket: t.ticket,
                        })
                        .collect(),
                    limits: Some(protocol::MediaLimits {
                        max_bitrate_kbps: a.limits.max_bitrate_kbps,
                        video: a.limits.video,
                        screen: a.limits.screen,
                    }),
                    e2ee: group,
                    role,
                    ..Join::default()
                },
            });
        }
    }
    let media = media
        .join(&j.room, user, role != protocol::ROLE_ATTENDEE)
        .await
        .map_err(unavailable)?;
    j.call.roster = st.e2ee.roster(&auth.org.org_id, &j.call.id);
    Ok(StartCallResponse {
        call: j.call,
        join: Join {
            allowed_origins: crate::features::origin_of(&media.url).into_iter().collect(),
            url: media.url,
            token: media.token,
            expires: media.expires_us,
            e2ee: group,
            role,
            ..Join::default()
        },
    })
}

/// Joins (and starts) one person may make in a minute: each mints tickets.
const JOINS_PER_PERSON: u32 = 10;
/// Joins of one call in a minute, everyone together.
const JOINS_PER_CALL: u32 = 100;

/// Charges a join to the person and, when it is known, to the call.
async fn join_rate(st: &AppState, auth: &Authed, call: Option<&str>) -> ApiResult<()> {
    let per_min = |n: u32| f64::from(n) / 60.0;
    take(
        st,
        &auth.org.org_id,
        "call-join-user",
        auth.user(),
        JOINS_PER_PERSON,
        per_min(JOINS_PER_PERSON),
    )?;
    if let Some(call) = call {
        // A webinar fills its audience at the start: as many joins a minute
        // as it holds people (P 9.5.5).
        let c = call.to_owned();
        let webinar = st
            .read(&auth.org, move |s| sql(s).call_webinar_qa(&c))
            .await
            .ok()
            .flatten()
            .is_some();
        let n = if webinar {
            let l = super::webinars::limits(st);
            JOINS_PER_CALL.max(l.attendees + l.stage)
        } else {
            JOINS_PER_CALL
        };
        take(st, &auth.org.org_id, "call-join-call", call, n, per_min(n))?;
    }
    Ok(())
}

pub async fn start(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    headers: HeaderMap,
    OptJson(req): OptJson<StartCall>,
) -> ApiResult<(StatusCode, Json<StartCallResponse>)> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    if req.webinar.is_some() {
        super::webinars::require(&st)?;
    }
    join_rate(&st, &auth, None).await?;
    let u = auth.user().to_owned();
    let (ww, uu) = (w.clone(), u.clone());
    let e2ee = req.e2ee.clone();
    let lim = super::webinars::limits(&st);
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).start_call(&ww, &uu, &c, req, lim)
        })
        .await?;
    let status = if r.value.started {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let held = (w.as_str(), bearer(&headers).unwrap_or_default());
    let answer = answer(&st, &auth, held, r.value, e2ee).await?;
    Ok((status, Json(answer)))
}

pub async fn join(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    headers: HeaderMap,
    OptJson(req): OptJson<CallJoinRequest>,
) -> ApiResult<Json<StartCallResponse>> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    join_rate(&st, &auth, Some(&id)).await?;
    let u = auth.user().to_owned();
    let (ww, uu) = (w.clone(), u.clone());
    let lim = super::webinars::limits(&st);
    let r = st
        .commit(&auth.org, move |s| sql(s).join_call(&ww, &uu, &id, lim))
        .await?;
    let held = (w.as_str(), bearer(&headers).unwrap_or_default());
    Ok(Json(answer(&st, &auth, held, r.value, req.e2ee).await?))
}

#[derive(serde::Deserialize)]
pub struct Invite {
    #[serde(default)]
    user_ids: Vec<String>,
}

/// A participant rings people into a call that has started.
pub async fn invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Invite>,
) -> ApiResult<Json<Call>> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    // Per call and per minute, and per person, over the stored bound per call.
    for _ in 0..req.user_ids.len().clamp(1, 8) {
        take(
            &st,
            &auth.org.org_id,
            "call-invite-call",
            &id,
            10,
            10.0 / 60.0,
        )?;
        take(
            &st,
            &auth.org.org_id,
            "call-invite-user",
            auth.user(),
            20,
            0.5,
        )?;
    }
    let u = auth.user().to_owned();
    let (w2, id2) = (w.clone(), id.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).invite_to_call(&w2, &u, &id2, &req.user_ids)
        })
        .await?;
    let mut call = r.value;
    call.roster = st.e2ee.roster(&auth.org.org_id, &id);
    Ok(Json(call))
}

pub async fn leave(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).leave_call(&u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn decline(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).decline_call(&u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn state(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(p): Body<PutCallState>,
) -> ApiResult<StatusCode> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (u, uu) = (auth.user().to_owned(), auth.user().to_owned());
    let call = id.clone();
    // The relay takes a limited number of cameras and screens at once.
    if let Some(relay) = st.features.relay()
        && (p.camera == Some(true) || p.screen == Some(true))
    {
        let (w2, u2, id2) = (w.clone(), u.clone(), id.clone());
        let c = st
            .read(&auth.org, move |s| sql(s).get_call(&w2, &u2, &id2))
            .await?;
        let others = |on: fn(&protocol::CallFlags) -> bool| {
            c.states
                .iter()
                .filter(|(who, f)| **who != u && on(f))
                .count()
        };
        let mine = c.states.get(&u).cloned().unwrap_or_default();
        let cfg = relay.config();
        let full = |asked: Option<bool>, now: bool, n: usize, cap: u32| {
            asked == Some(true) && !now && n >= cap as usize
        };
        if full(p.camera, mine.camera, others(|f| f.camera), cfg.max_video) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "The call has as many cameras on as it takes.",
            ));
        }
        if full(p.screen, mine.screen, others(|f| f.screen), cfg.max_screen) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "The call has as many screen shares as it takes.",
            ));
        }
    }
    let r = st
        .commit(&auth.org, move |s| sql(s).set_call_state(&uu, &id, &p))
        .await?;
    // A change inside the rate window is dropped without a signal. An
    // attendee's hand goes to the stage only (P 9.5.5).
    if let Some((ws, _, f, true)) = r.value {
        super::webinars::announce_hand(&st, &auth.org, &ws, &call, &u, f.hand).await;
    } else if let Some((ws, conv, f, false)) = r.value {
        let c2 = conv.clone();
        let audience = st
            .read(&auth.org, move |s| s.conversation_audience(&c2))
            .await?;
        st.bus.publish(BusMessage::Ephemeral {
            key: WsKey {
                org: auth.org.org_id.clone(),
                ws,
            },
            audience,
            exclude: Some(u.clone()),
            event: CallStateEvent {
                call,
                conversation: conv,
                user: u,
                flags: f,
            }
            .into_ephemeral(),
        });
    }
    Ok(StatusCode::NO_CONTENT)
}

/// A short-lived reaction for the call's participants (P 9.5). Nothing is
/// stored and the relay has no packet for it, so it is only this frame.
pub async fn react(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PostCallReaction>,
) -> ApiResult<StatusCode> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let emoji = req.emoji.trim().to_owned();
    let n = emoji.chars().count();
    if n == 0 || n > MAX_REACTION_CHARS || emoji.chars().any(char::is_control) {
        return Err(ApiError::field(
            "emoji",
            format!("emoji is 1 to {MAX_REACTION_CHARS} characters"),
        ));
    }
    let (user, call) = (auth.user().to_owned(), id.clone());
    let audience = {
        let (u, c, ws) = (user.clone(), call.clone(), w.clone());
        st.read(&auth.org, move |s| {
            sql(s).call_reaction_audience(&ws, &u, &c)
        })
        .await?
    };
    // Per person and per call, over the stored bound.
    take(
        &st,
        &auth.org.org_id,
        "call-reaction",
        &format!("{call}\u{0}{user}"),
        REACTION_BURST,
        REACTION_PER_S,
    )?;
    // An attendee's reaction is summed into `call_reactions` (P 9.5.5).
    let (c2, u2) = (call.clone(), user.clone());
    if st
        .read(&auth.org, move |s| sql(s).call_role_of(&c2, &u2))
        .await?
        == protocol::ROLE_ATTENDEE
    {
        st.webinars.reaction(&auth.org.org_id, &w, &call, &emoji);
        return Ok(StatusCode::NO_CONTENT);
    }
    st.bus.publish(BusMessage::Ephemeral {
        key: WsKey {
            org: auth.org.org_id.clone(),
            ws: w,
        },
        audience,
        exclude: Some(user.clone()),
        event: CallReaction {
            call,
            user,
            emoji,
            ts: st.clock.now_us(),
        }
        .into_ephemeral(),
    });
    Ok(StatusCode::NO_CONTENT)
}

/// Removes a participant: the starter or a conversation manager, with a
/// leave's effects and their media sessions closed at once.
pub async fn remove_participant(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, user)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require_calls(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (actor, call, target) = (auth.user().to_owned(), id.clone(), user.clone());
    st.commit(&auth.org, move |s| {
        sql(s).remove_call_participant(&w, &actor, &call, &target)
    })
    .await?;
    // The commit follows the call's participants on the relay already; this
    // also reaches an external media server.
    st.features.media().remove(&auth.org.org_id, &id, &user);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Page<Call>>> {
    require_calls(&st)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let mut items = st
        .read(&auth.org, move |s| sql(s).list_calls(&w, &u))
        .await?;
    for c in &mut items {
        c.roster = st.e2ee.roster(&auth.org.org_id, &c.id);
    }
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Call>> {
    require_calls(&st)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let (w2, id2) = (w.clone(), id.clone());
    let mut call = st
        .read(&auth.org, move |s| sql(s).get_call(&w2, &u, &id2))
        .await?;
    call.roster = st.e2ee.roster(&auth.org.org_id, &id);
    Ok(Json(call))
}

/// A route of the call's key distribution: the media must be the built-in
/// relay, the caller a member of the workspace and a current participant of a
/// live call (D 6.2).
async fn require_e2ee_call(
    st: &AppState,
    auth: &Authed,
    w: &str,
    id: &str,
    write: bool,
) -> ApiResult<()> {
    require_calls(st)?;
    if st.features.relay().is_none() {
        return Err(ApiError::unsupported());
    }
    if write {
        auth.require_write()?;
    }
    workspace_role(st, auth, w).await?;
    let (u, ws, call) = (auth.user().to_owned(), w.to_owned(), id.to_owned());
    let visible = st
        .read(&auth.org, move |s| sql(s).get_call(&ws, &u, &call))
        .await
        .map_err(|_| ApiError::not_found("call"))?;
    if visible.ended.is_some() {
        return Err(ApiError::not_found("call"));
    }
    let (u, call) = (auth.user().to_owned(), id.to_owned());
    let live = st
        .read(&auth.org, move |s| sql(s).is_call_participant(&u, &call))
        .await?;
    if !live {
        return Err(ApiError::new(ErrorCode::Forbidden, "Join the call first."));
    }
    st.settle_group(&auth.org, id).await;
    Ok(())
}

/// `POST /v1/workspaces/{w}/calls/{id}/e2ee/group` (D 6.2).
pub async fn e2ee_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<CallE2eeGroup>,
) -> ApiResult<StatusCode> {
    require_e2ee_call(&st, &auth, &w, &id, true).await?;
    let device = auth.principal.device_id.clone();
    let user = auth.user().to_owned();
    let identity = device_identity(&st, &auth).await?;
    let created = st
        .e2ee
        .create(
            &auth.org.org_id,
            &id,
            &req.group_id,
            req.replaces.as_deref(),
            &user,
            &device,
            identity,
        )
        .map_err(e2ee_err)?;
    if let Some(reset) = created.reset {
        announce_reset(&st, &auth, &w, &id, &req.group_id, &user, &device, reset).await;
    }
    let call = id.clone();
    st.commit(&auth.org, move |s| sql(s).touch_call(&call))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// After a group reset (P 9.5.3): tells the other member devices the new
/// group, hands the claimant the key packages that stayed pending (the new
/// creator Welcomes them), and sends every admitted guest a fresh `admitted`
/// frame so it starts a new session on the new group.
#[allow(clippy::too_many_arguments)]
async fn announce_reset(
    st: &Arc<AppState>,
    auth: &Authed,
    w: &str,
    id: &str,
    group_id: &str,
    user: &str,
    device: &str,
    reset: e2ee::Reset,
) {
    let key = WsKey {
        org: auth.org.org_id.clone(),
        ws: w.to_owned(),
    };
    st.fanout.send_to_devices(
        &key,
        &reset.devices,
        &Ephemeral::CallE2eeGroupReset {
            call: id.to_owned(),
            group_id: group_id.to_owned(),
        },
    );
    let me = [(user.to_owned(), device.to_owned())];
    for kp in reset.key_packages {
        // As `e2ee_key_packages`: only an attendee's package carries its key.
        let identity_key = st
            .e2ee
            .is_attendee(&auth.org.org_id, id, &kp.user)
            .then_some(kp.identity)
            .flatten();
        st.fanout.send_to_devices(
            &key,
            &me,
            &Ephemeral::CallE2eeKeyPackage {
                call: id.to_owned(),
                device: kp.device,
                user: kp.user,
                key_package: e2ee::b64(&kp.bytes),
                identity_key,
            },
        );
    }
    if reset.guests.is_empty() {
        return;
    }
    let screen = super::webinars::guest_screen(st, &auth.org, w).await;
    for guest in reset.guests {
        if let Some(frame) = super::call_guests::tickets(st, &auth.org, id, &guest, screen).await {
            st.guests
                .admitted(&auth.org.org_id, id, &guest, crate::guests::frame(&frame));
        }
    }
}

/// `POST /v1/workspaces/{w}/calls/{id}/e2ee/key-packages` (D 6.2).
pub async fn e2ee_key_packages(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<CallE2eeKeyPackage>,
) -> ApiResult<StatusCode> {
    require_e2ee_call(&st, &auth, &w, &id, true).await?;
    let user = auth.user().to_owned();
    let device = auth.principal.device_id.clone();
    let raw = e2ee::unb64(&req.key_package)
        .ok_or_else(|| ApiError::field("key_package", "not base64url"))?;
    if raw.len() > e2ee::MAX_KEY_PACKAGE {
        return Err(e2ee_err(E2eeError::TooLarge("key_package")));
    }
    let parsed = e2ee::parse_key_package(&raw)
        .ok_or_else(|| ApiError::field("key_package", "the MLS key package is malformed"))?;
    let identity = String::from_utf8(parsed.identity)
        .map_err(|_| ApiError::field("key_package", "the credential identity is not text"))?;
    if identity != format!("{user}/{device}") {
        return Err(ApiError::field(
            "key_package",
            "the credential is not this device's <user>/<device>",
        ));
    }
    let d = device.clone();
    let row = st.read(&auth.org, move |s| sql(s).get_device(&d)).await?;
    let Some(expected) = row.and_then(|d| d.call_identity) else {
        return Err(ApiError::field(
            "key_package",
            "register the device's call identity key first",
        ));
    };
    let expected = e2ee::unb64(&expected).ok_or_else(|| {
        ApiError::field(
            "key_package",
            "the device's call identity key is not base64url",
        )
    })?;
    if parsed.signature_key != expected {
        return Err(ApiError::field(
            "key_package",
            "the key package's signature key is not this device's call identity key",
        ));
    }
    e2ee_take(
        &st,
        "call-e2ee-key-package",
        &format!("{}\u{0}{id}\u{0}{device}", auth.org.org_id),
        5,
        5.0 / 60.0,
    )?;
    let recipients = st
        .e2ee
        .key_package(&auth.org.org_id, &id, &user, &device, raw)
        .map_err(e2ee_err)?;
    // An attendee is not on the call's roster: the stage learns its key
    // from the frame (P 9.5.5).
    let identity_key = st
        .e2ee
        .is_attendee(&auth.org.org_id, &id, &user)
        .then(|| e2ee::b64(&parsed.signature_key));
    let event = Ephemeral::CallE2eeKeyPackage {
        call: id.clone(),
        device: device.clone(),
        user: user.clone(),
        key_package: req.key_package,
        identity_key,
    };
    st.fanout.send_to_devices(
        &WsKey {
            org: auth.org.org_id.clone(),
            ws: w,
        },
        &recipients,
        &event,
    );
    Ok(StatusCode::ACCEPTED)
}

/// `POST /v1/workspaces/{w}/calls/{id}/e2ee/commits` (D 6.2 and 5.4).
pub async fn e2ee_commit(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    super::extract::LargeJson(req): super::extract::LargeJson<CallE2eeCommit>,
) -> ApiResult<StatusCode> {
    require_e2ee_call(&st, &auth, &w, &id, true).await?;
    let user = auth.user().to_owned();
    let device = auth.principal.device_id.clone();
    let commit =
        e2ee::unb64(&req.commit).ok_or_else(|| ApiError::field("commit", "not base64url"))?;
    let welcome = match req.welcome.as_deref() {
        Some(w) => Some(e2ee::unb64(w).ok_or_else(|| ApiError::field("welcome", "not base64url"))?),
        None => None,
    };
    // Ten a second per device and call, then 429 with retry_after_s. The
    // call's own ten a second (D 6.4) is spent only by a commit that wins
    // the epoch's compare-and-set, inside the group: one device's lost or
    // stale commits cannot starve the committer.
    e2ee_take(
        &st,
        "call-e2ee-commit",
        &format!("{}\u{0}{id}\u{0}{device}", auth.org.org_id),
        10,
        10.0,
    )?;
    let accepted = st
        .e2ee
        .commit(
            &auth.org.org_id,
            &id,
            &user,
            &device,
            crate::e2ee::CommitRequest {
                epoch: req.epoch,
                bytes: commit,
                welcome,
                welcome_to: &req.welcome_to,
            },
        )
        .map_err(e2ee_err)?;
    let key = WsKey {
        org: auth.org.org_id.clone(),
        ws: w.clone(),
    };
    let commit_event = Ephemeral::CallE2eeCommit {
        call: id.clone(),
        epoch: accepted.epoch,
        commit: e2ee::b64(&accepted.commit),
    };
    st.fanout
        .send_to_devices(&key, &accepted.devices, &commit_event);
    for guest in &accepted.guests {
        st.guests.send(
            &auth.org.org_id,
            &id,
            guest,
            crate::guests::frame(&protocol::CallGuestFrame::E2eeCommit {
                call: id.clone(),
                epoch: accepted.epoch,
                commit: e2ee::b64(&accepted.commit),
            }),
        );
    }
    if let Some(welcome) = &accepted.welcome {
        let welcome_event = Ephemeral::CallE2eeWelcome {
            call: id.clone(),
            epoch: accepted.epoch,
            welcome: e2ee::b64(welcome),
        };
        st.fanout
            .send_to_devices(&key, &accepted.welcome_devices, &welcome_event);
        for guest in &accepted.welcome_guests {
            st.guests.send(
                &auth.org.org_id,
                &id,
                guest,
                crate::guests::frame(&protocol::CallGuestFrame::E2eeWelcome {
                    call: id.clone(),
                    epoch: accepted.epoch,
                    welcome: e2ee::b64(welcome),
                }),
            );
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CommitsQuery {
    #[serde(default)]
    after: u64,
}

/// `GET /v1/workspaces/{w}/calls/{id}/e2ee/commits?after={epoch}` (D 6.2).
pub async fn e2ee_commits(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<CommitsQuery>,
) -> ApiResult<Json<CallE2eeCommits>> {
    require_e2ee_call(&st, &auth, &w, &id, false).await?;
    let user = auth.user().to_owned();
    let device = auth.principal.device_id.clone();
    let page = st
        .e2ee
        .commits(&auth.org.org_id, &id, &user, &device, q.after)
        .map_err(e2ee_err)?;
    Ok(Json(page))
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/workspaces/{w}/calls", get(list))
        .route("/v1/workspaces/{w}/calls/{id}", get(get_one))
        .route("/v1/workspaces/{w}/calls/{id}/join", post(join))
        .route("/v1/workspaces/{w}/calls/{id}/invite", post(invite))
        .route("/v1/workspaces/{w}/calls/{id}/leave", post(leave))
        .route("/v1/workspaces/{w}/calls/{id}/decline", post(decline))
        .route("/v1/workspaces/{w}/calls/{id}/state", put(state))
        .route("/v1/workspaces/{w}/calls/{id}/reactions", post(react))
        .route("/v1/workspaces/{w}/calls/{id}/e2ee/group", post(e2ee_group))
        .route(
            "/v1/workspaces/{w}/calls/{id}/e2ee/key-packages",
            post(e2ee_key_packages),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/e2ee/commits",
            get(e2ee_commits).post(e2ee_commit),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/participants/{user}",
            delete(remove_participant),
        )
        .route("/v1/workspaces/{w}/conversations/{c}/calls", post(start))
}
