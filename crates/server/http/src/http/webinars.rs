//! Webinars (P 9.5.5): roles, the attendee list, questions, and the frames
//! the stage and the audience get. The start, join, state and reaction
//! routes of a webinar are the call routes (`calls.rs`), which call in here.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch, post, put};
use parla_server_ext::MediaRights;
use protocol::{
    CallAttendee, CallGuestFrame, CallQuestion, Ephemeral, Page, PatchCallQuestion,
    PostCallQuestion, PutCallRole, ROLE_ATTENDEE,
};
use serde::Deserialize;

use super::commands::take;
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::realtime::{BusMessage, WsKey};
use crate::state::AppState;
use crate::store::{QuestionNotice, RoleChange, WebinarLimits, sql};

/// Questions one person may ask in ten seconds.
pub const QUESTIONS_PER_10_S: u32 = 1;
/// Votes one person may cast or take back in ten seconds.
pub const VOTES_PER_10_S: u32 = 20;
/// Attendees one page lists at most, and by default.
pub const MAX_PAGE: usize = 200;
pub const DEFAULT_PAGE: usize = 100;

/// Whether this server runs webinars: they need the built-in relay (roles
/// on media sessions) and the calls' groups (P 9.5.5).
pub fn on(st: &AppState) -> bool {
    st.features.media().enabled() && st.features.relay().is_some()
}

/// `422 unsupported` unless webinars are on.
pub fn require(st: &AppState) -> ApiResult<()> {
    if on(st) {
        Ok(())
    } else {
        Err(ApiError::unsupported())
    }
}

/// The stage and audience limits of the relay's configuration.
pub fn limits(st: &AppState) -> WebinarLimits {
    st.features
        .relay()
        .map(|r| r.config().webinar_limits())
        .unwrap_or_default()
}

/// The media rights of a role: an attendee sends nothing; a guest on the
/// stage shares a screen only under `call_guest_screen`.
pub fn rights(role: &str, guest_screen: bool) -> MediaRights {
    if role == ROLE_ATTENDEE {
        MediaRights {
            publish: false,
            screen: false,
            audience: true,
        }
    } else {
        MediaRights {
            publish: true,
            screen: guest_screen,
            audience: false,
        }
    }
}

fn key(org: &str, ws: &str) -> WsKey {
    WsKey {
        org: org.to_owned(),
        ws: ws.to_owned(),
    }
}

/// Whether an admitted guest may share a screen (`call_guest_screen`). No,
/// when the setting cannot be read.
pub async fn guest_screen(st: &AppState, org: &crate::http::extract::Org, ws: &str) -> bool {
    let ws = ws.to_owned();
    st.read(org, move |s| {
        sql(s).call_guest_policy(&ws).map(|p| p.screen)
    })
    .await
    .unwrap_or(false)
}

/// The effects of a role change outside the store: the person is told on
/// every socket, and their media sessions get the rights of the role the
/// store holds now, which a later change may have set already.
pub async fn announce_role(st: &AppState, org: &crate::http::extract::Org, change: &RoleChange) {
    if let Some(relay) = st.features.relay() {
        let (org, call, user) = (org.org_id.clone(), change.call.clone(), change.user.clone());
        // On its own task: it may hold rights back while the store does not
        // answer, and gives them back even when this request is dropped.
        let settled = tokio::spawn(async move { relay.settle_rights(&org, &call, &user).await });
        let _ = settled.await;
    }
    // This change's own frame goes out even when a later one is stored: any
    // change turns the microphone and camera off, and the client learns that
    // from the frame.
    send_role(st, &org.org_id, change);
    follow_role(st, org, change.clone()).await;
}

/// The person's sockets hear of the role in `told`.
fn send_role(st: &AppState, org: &str, told: &RoleChange) {
    if let Some(guest) = told.user.strip_prefix("guest:") {
        st.guests.send(
            org,
            &told.call,
            guest,
            crate::guests::frame(&CallGuestFrame::Role {
                call: told.call.clone(),
                role: told.role.clone(),
            }),
        );
    } else {
        st.bus.publish(BusMessage::Ephemeral {
            key: key(org, &told.workspace),
            audience: vec![told.user.clone()],
            exclude: None,
            event: Ephemeral::CallRole {
                call: told.call.clone(),
                user: told.user.clone(),
                role: told.role.clone(),
                by: told.by.clone(),
            },
        });
    }
}

/// The waits before the role is read again after a failed read.
const ROLE_READ_WAITS: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_millis(1600),
];

/// After a frame said `told.role`: says the stored role until the last frame
/// sent agrees with it. Changes close together may send their frames in any
/// order; whoever sends one reads the store after it, so the last to send is
/// the one that checks it.
pub(super) async fn follow_role(
    st: &AppState,
    org: &crate::http::extract::Org,
    mut told: RoleChange,
) {
    let mut waits = ROLE_READ_WAITS.iter();
    loop {
        let (call, user) = (told.call.clone(), told.user.clone());
        let stored = st
            .read(org, move |s| {
                let s = sql(s);
                if !s.is_call_participant(&user, &call)? {
                    return Ok(None);
                }
                s.call_webinar_role(&call, &user)
            })
            .await;
        match stored {
            Ok(Some((role, _))) if role != told.role => {
                told.role = role;
                send_role(st, &org.org_id, &told);
            }
            // Said already, or no longer in the call.
            Ok(_) => return,
            Err(_) => match waits.next() {
                Some(wait) => tokio::time::sleep(*wait).await,
                // The relay holds the person to the stored role whatever
                // their buttons say.
                None => return,
            },
        }
    }
}

/// `call_hand`: an attendee's hand, to the stage's event sockets only.
pub async fn announce_hand(
    st: &AppState,
    org: &crate::http::extract::Org,
    ws: &str,
    call: &str,
    user: &str,
    hand: bool,
) {
    let c = call.to_owned();
    let Ok(Some((_, _, people))) = st.read(org, move |s| sql(s).call_people(&c)).await else {
        return;
    };
    let stage: Vec<String> = people
        .stage
        .into_iter()
        .filter(|u| !u.starts_with("guest:"))
        .collect();
    st.bus.publish(BusMessage::Ephemeral {
        key: key(&org.org_id, ws),
        audience: stage,
        exclude: Some(user.to_owned()),
        event: Ephemeral::CallHand {
            call: call.to_owned(),
            user: user.to_owned(),
            hand,
            ts: st.clock.now_us(),
        },
    });
}

/// `call_question`: to everyone in the call (guests on their socket); a
/// dismissed question only to the stage and its author.
pub fn announce_question(st: &AppState, org: &str, call: &str, n: &QuestionNotice) {
    let mut q: CallQuestion = n.question.shown(None, false);
    q.deleted = n.deleted;
    let hidden = q.state == "dismissed" && !n.deleted;
    let author = n.question.author.as_str();
    let to: Vec<&String> = n
        .people
        .stage
        .iter()
        .chain(
            n.people
                .audience
                .iter()
                .filter(|u| !hidden || u.as_str() == author),
        )
        .collect();
    let members: Vec<String> = to
        .iter()
        .filter(|u| !u.starts_with("guest:"))
        .map(|u| (*u).clone())
        .collect();
    st.bus.publish(BusMessage::Ephemeral {
        key: key(org, &n.workspace),
        audience: members,
        exclude: None,
        event: Ephemeral::CallQuestion {
            call: call.to_owned(),
            question: q.clone(),
        },
    });
    let frame = crate::guests::frame(&CallGuestFrame::Question { question: q });
    for g in to.iter().filter_map(|u| u.strip_prefix("guest:")) {
        st.guests.send(org, call, g, frame.clone());
    }
}

/// Charges one question to its author: one every ten seconds.
pub fn question_rate(st: &AppState, org: &str, call: &str, who: &str) -> ApiResult<()> {
    take(
        st,
        org,
        "call-question",
        &format!("{call}\u{0}{who}"),
        QUESTIONS_PER_10_S,
        f64::from(QUESTIONS_PER_10_S) / 10.0,
    )
}

/// Charges one vote: twenty per ten seconds.
pub fn vote_rate(st: &AppState, org: &str, call: &str, who: &str) -> ApiResult<()> {
    take(
        st,
        org,
        "call-question-vote",
        &format!("{call}\u{0}{who}"),
        VOTES_PER_10_S,
        f64::from(VOTES_PER_10_S) / 10.0,
    )
}

// ------------------------------------------------------------------ routes

/// `PUT /v1/workspaces/{w}/calls/{id}/roles/{user}`.
pub async fn put_role(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, user)): P<(String, String, String)>,
    Body(req): Body<PutCallRole>,
) -> ApiResult<StatusCode> {
    require(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (actor, lim) = (auth.user().to_owned(), limits(&st));
    // In a task of its own: a client that hangs up drops this handler, and a
    // committed change must still reach the media sessions.
    let done = tokio::spawn(async move {
        let change = st
            .commit(&auth.org, move |s| {
                sql(s).set_call_role(&w, &actor, &id, &user, &req.role, lim)
            })
            .await?
            .value;
        if let Some(c) = change {
            announce_role(&st, &auth.org, &c).await;
        }
        Ok::<_, ApiError>(StatusCode::NO_CONTENT)
    });
    match done.await {
        Ok(r) => r,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

#[derive(Deserialize)]
pub struct PageQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /v1/workspaces/{w}/calls/{id}/attendees`.
pub async fn attendees(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<PageQuery>,
) -> ApiResult<Json<Page<CallAttendee>>> {
    require(&st)?;
    workspace_role(&st, &auth, &w).await?;
    let limit = q.limit.unwrap_or(DEFAULT_PAGE);
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(ApiError::field("limit", "limit is 1 to 200"));
    }
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            sql(s).call_attendees(&w, &u, &id, q.cursor.as_deref(), limit)
        })
        .await?,
    ))
}

#[derive(serde::Serialize)]
pub struct Items<T> {
    items: Vec<T>,
}

/// `GET /v1/workspaces/{w}/calls/{id}/questions`.
pub async fn list_questions(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Items<CallQuestion>>> {
    require(&st)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).call_questions(&w, &u, &id))
        .await?;
    Ok(Json(Items { items }))
}

/// `POST /v1/workspaces/{w}/calls/{id}/questions`.
pub async fn ask(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PostCallQuestion>,
) -> ApiResult<(StatusCode, Json<CallQuestion>)> {
    require(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let who = auth.user().to_owned();
    let (u, call) = (who.clone(), id.clone());
    // The rules come first (a webinar with questions, the caller in it),
    // the rate after them: a refused question costs nothing.
    let (w2, c2, u2) = (w.clone(), id.clone(), who.clone());
    st.read(&auth.org, move |s| sql(s).call_questions(&w2, &u2, &c2))
        .await?;
    crate::store::question_text(&req.text)?;
    question_rate(&st, &auth.org.org_id, &id, &who)?;
    let n = st
        .commit(&auth.org, move |s| {
            sql(s).ask_call_question(&w, &u, &call, &req.text, req.anonymous)
        })
        .await?
        .value;
    announce_question(&st, &auth.org.org_id, &id, &n);
    Ok((
        StatusCode::CREATED,
        Json(n.question.shown(Some(&who), false)),
    ))
}

async fn vote(
    st: Arc<AppState>,
    auth: Authed,
    w: String,
    id: String,
    q: String,
    on: bool,
) -> ApiResult<StatusCode> {
    require(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let who = auth.user().to_owned();
    vote_rate(&st, &auth.org.org_id, &id, &who)?;
    let (call, qq) = (id.clone(), q.clone());
    let changed = st
        .commit(&auth.org, move |s| {
            sql(s).vote_call_question(&w, &who, &call, &qq, on)
        })
        .await?
        .value;
    if let Some(ws) = changed {
        st.webinars.vote(&auth.org.org_id, &ws, &id, &q);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{w}/calls/{id}/questions/{q}/vote`.
pub async fn put_vote(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, q)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    vote(st, auth, w, id, q, true).await
}

/// `DELETE /v1/workspaces/{w}/calls/{id}/questions/{q}/vote`.
pub async fn delete_vote(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, q)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    vote(st, auth, w, id, q, false).await
}

/// `PATCH /v1/workspaces/{w}/calls/{id}/questions/{q}`.
pub async fn patch_question(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, q)): P<(String, String, String)>,
    Body(req): Body<PatchCallQuestion>,
) -> ApiResult<Json<CallQuestion>> {
    require(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let who = auth.user().to_owned();
    let (u, call, qq, w2) = (who.clone(), id.clone(), q.clone(), w.clone());
    let n = st
        .commit(&auth.org, move |s| {
            sql(s).set_call_question_state(&w, &u, &call, &qq, &req.state)
        })
        .await?
        .value;
    if let Some(n) = &n {
        announce_question(&st, &auth.org.org_id, &id, n);
    }
    // The question as the caller sees it now.
    let items = st
        .read(&auth.org, move |s| sql(s).call_questions(&w2, &who, &id))
        .await?;
    items
        .into_iter()
        .find(|x| x.id == q)
        .map(Json)
        .ok_or_else(|| ApiError::not_found("question"))
}

/// `DELETE /v1/workspaces/{w}/calls/{id}/questions/{q}`.
pub async fn delete_question(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, q)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    require(&st)?;
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let who = auth.user().to_owned();
    let call = id.clone();
    let n = st
        .commit(&auth.org, move |s| {
            sql(s).delete_call_question(&w, &who, &call, &q)
        })
        .await?
        .value;
    announce_question(&st, &auth.org.org_id, &id, &n);
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/workspaces/{w}/calls/{id}/roles/{user}", put(put_role))
        .route("/v1/workspaces/{w}/calls/{id}/attendees", get(attendees))
        .route(
            "/v1/workspaces/{w}/calls/{id}/questions",
            post(ask).get(list_questions),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/questions/{q}",
            patch(patch_question).delete(delete_question),
        )
        .route(
            "/v1/workspaces/{w}/calls/{id}/questions/{q}/vote",
            put(put_vote).delete(delete_vote),
        )
}
