//! Webinars on this server (protocol §9.5.5, design doc
//! `docs/specs/2026-11-29-call-webinars-design.md` §3): the wire models of
//! the webinar routes and frames, and their mapping onto the neutral
//! `domain` types. The routes live in `provider.rs` next to the other call
//! routes; the frames reach the running call through `e2ee::KeyRouter`.

use std::collections::{BTreeMap, HashMap};

use domain::{
    CallAttendee, CallAttendeePage, CallQuestion, CallQuestionState, CallRole, CallSignal,
};
use protocol as p;
use serde::{Deserialize, Serialize};

/// The capability (§12). Named here until `protocol::caps` has it.
pub const CALL_WEBINARS: &str = "call_webinars";

/// Attendees per page the provider asks for (the route allows 1 to 200).
pub const ATTENDEES_PAGE: u32 = 200;
/// Pages the audience list follows at most (900 attendees fit in five).
pub const MAX_AUDIENCE_PAGES: usize = 10;

pub fn role_wire(r: CallRole) -> &'static str {
    match r {
        CallRole::Host => "host",
        CallRole::Panelist => "panelist",
        CallRole::Attendee => "attendee",
    }
}

pub fn role(s: &str) -> Option<CallRole> {
    match s {
        "host" => Some(CallRole::Host),
        "panelist" => Some(CallRole::Panelist),
        "attendee" => Some(CallRole::Attendee),
        _ => None,
    }
}

pub fn state_wire(s: CallQuestionState) -> &'static str {
    match s {
        CallQuestionState::Open => "open",
        CallQuestionState::Answered => "answered",
        CallQuestionState::Dismissed => "dismissed",
    }
}

fn state(s: &str) -> CallQuestionState {
    match s {
        "answered" => CallQuestionState::Answered,
        "dismissed" => CallQuestionState::Dismissed,
        _ => CallQuestionState::Open,
    }
}

// ------------------------------------------------------------------ routes

/// The `webinar` object of `POST /conversations/{c}/calls`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WebinarBody {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub panelists: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    pub qa: bool,
}

impl From<&domain::WebinarStart> for WebinarBody {
    fn from(w: &domain::WebinarStart) -> Self {
        Self {
            panelists: w.panelists.iter().map(|u| u.0.to_string()).collect(),
            hosts: w.hosts.iter().map(|u| u.0.to_string()).collect(),
            qa: w.qa,
        }
    }
}

/// A start or join body with the optional `webinar` object.
#[derive(Serialize)]
pub struct StartBody<'a> {
    #[serde(flatten)]
    pub call: &'a p::StartCall,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webinar: Option<WebinarBody>,
}

/// `Call.webinar`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CallWebinar {
    /// Stage people: `host` or `panelist`.
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
    #[serde(default)]
    pub attendees: u32,
    #[serde(default)]
    pub hands: u32,
    #[serde(default)]
    pub qa: bool,
}

/// What a webinar adds to a `Call` (`kind`, `webinar`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CallKind {
    /// `meeting` or `webinar`.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub webinar: Option<CallWebinar>,
}

impl CallKind {
    pub fn is_webinar(&self) -> bool {
        self.kind.as_deref() == Some("webinar") || self.webinar.is_some()
    }
}

#[derive(Default, Deserialize)]
struct JoinRole {
    #[serde(default)]
    role: Option<String>,
}

#[derive(Default, Deserialize)]
struct StartExtra {
    #[serde(default)]
    call: CallKind,
    #[serde(default)]
    join: JoinRole,
}

/// A start or join answer with what a webinar adds: the call's kind and
/// this person's role (`panelist` when the server does not say).
pub fn start_answer(
    v: serde_json::Value,
) -> Result<(p::StartCallResponse, CallKind, CallRole), String> {
    let extra: StartExtra = serde_json::from_value(v.clone()).unwrap_or_default();
    let r: p::StartCallResponse = serde_json::from_value(v).map_err(|e| e.to_string())?;
    let role = extra
        .join
        .role
        .as_deref()
        .and_then(role)
        .unwrap_or(CallRole::Panelist);
    Ok((r, extra.call, role))
}

#[derive(Serialize)]
pub struct PutRole {
    pub role: &'static str,
}

#[derive(Serialize)]
pub struct PostQuestion<'a> {
    pub text: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub anonymous: bool,
}

#[derive(Serialize)]
pub struct PatchQuestion {
    pub state: &'static str,
}

/// A Question on the wire.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct WireQuestion {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub anonymous: bool,
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub votes: u32,
    #[serde(default)]
    pub voted: bool,
    #[serde(default)]
    pub mine: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub deleted: bool,
}

impl From<WireQuestion> for CallQuestion {
    fn from(q: WireQuestion) -> Self {
        CallQuestion {
            id: q.id,
            text: q.text,
            // Never shown for an anonymous question, whatever was sent.
            author: q.author.filter(|_| !q.anonymous),
            anonymous: q.anonymous,
            ts: q.ts,
            votes: q.votes,
            voted: q.voted,
            mine: q.mine,
            state: state(&q.state),
            deleted: q.deleted,
        }
    }
}

#[derive(Deserialize)]
pub struct Questions {
    #[serde(default)]
    pub items: Vec<WireQuestion>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct WireAttendee {
    pub user: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub guest: bool,
    #[serde(default)]
    pub hand: bool,
    #[serde(default)]
    pub hand_ts: Option<u64>,
    #[serde(default)]
    pub joined: u64,
}

#[derive(Deserialize)]
pub struct Attendees {
    #[serde(default)]
    pub items: Vec<WireAttendee>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// A guest attendee as the call names them everywhere: `guest:<id>`.
fn attendee_user(a: &WireAttendee) -> String {
    if a.guest && !a.user.starts_with("guest:") {
        format!("guest:{}", a.user)
    } else {
        a.user.clone()
    }
}

impl From<Attendees> for CallAttendeePage {
    fn from(a: Attendees) -> Self {
        CallAttendeePage {
            items: a
                .items
                .into_iter()
                .map(|w| CallAttendee {
                    user: attendee_user(&w),
                    display_name: w.display_name,
                    guest: w.guest,
                    hand: w.hand,
                    hand_ts: w.hand_ts,
                    joined: w.joined,
                })
                .collect(),
            next_cursor: a.next_cursor.filter(|c| !c.is_empty()),
        }
    }
}

pub fn attendees_path(w: &str, call: &str, cursor: Option<&str>, limit: u32) -> String {
    let mut path = format!("{}/attendees?limit={limit}", p::paths::call(w, call));
    if let Some(c) = cursor {
        path.push_str("&cursor=");
        path.push_str(&p::encode_component(c));
    }
    path
}

pub fn role_path(w: &str, call: &str, user: &str) -> String {
    format!(
        "{}/roles/{}",
        p::paths::call(w, call),
        p::encode_component(user)
    )
}

pub fn questions_path(w: &str, call: &str) -> String {
    format!("{}/questions", p::paths::call(w, call))
}

pub fn question_path(w: &str, call: &str, q: &str) -> String {
    format!("{}/{}", questions_path(w, call), p::encode_component(q))
}

pub fn vote_path(w: &str, call: &str, q: &str) -> String {
    format!("{}/vote", question_path(w, call, q))
}

/// `DELETE /calls/{id}/participants/{user}`, or `.../guests/{g}` for a
/// guest (`guest:<id>`): removes someone from the call (§3.2).
pub fn remove_path(w: &str, call: &str, user: &str) -> String {
    match user.strip_prefix("guest:") {
        Some(g) => format!(
            "{}/guests/{}",
            p::paths::call(w, call),
            p::encode_component(g)
        ),
        None => format!(
            "{}/participants/{}",
            p::paths::call(w, call),
            p::encode_component(user)
        ),
    }
}

/// `POST /calls/{id}/guest-links`.
pub fn guest_links_path(w: &str, call: &str) -> String {
    format!("{}/guest-links", p::paths::call(w, call))
}

/// The body of a webinar's guest link (§3.6): guests go straight into the
/// audience unless `lobby`.
#[derive(Serialize)]
pub struct GuestLinkBody {
    pub lobby: bool,
}

/// What a call object adds for a live_call: the webinar's numbers, `None` for
/// a meeting.
pub fn live_call_webinar(k: &CallKind) -> Option<domain::LiveCallWebinar> {
    k.is_webinar().then(|| {
        let w = k.webinar.clone().unwrap_or_default();
        domain::LiveCallWebinar {
            attendees: w.attendees,
            hands: w.hands,
            qa: w.qa,
            hosts: w
                .roles
                .iter()
                .filter(|(_, r)| r.as_str() == "host")
                .map(|(u, _)| domain::UserId(u.as_str().into()))
                .collect(),
        }
    })
}

#[derive(Default, Deserialize)]
struct FrameCall {
    #[serde(default)]
    call: CallKind,
}

/// The role `me` has in the call: whoever is not on the stage list of a
/// webinar is in its audience. `None` in a meeting.
pub fn role_in(k: &CallKind, me: &str) -> Option<CallRole> {
    k.is_webinar().then(|| {
        k.webinar
            .as_ref()
            .and_then(|w| w.roles.get(me))
            .and_then(|r| role(r))
            .unwrap_or(CallRole::Attendee)
    })
}

/// Reads `me`'s role in `call` from the call itself (`GET /calls/{id}`).
pub fn read_role(
    api: &crate::api::Api,
    rt: &std::sync::Arc<dyn crate::runtime::Runtime>,
    call: &str,
    me: &str,
) -> crate::signals::ReadRole {
    let (api, rt, me) = (api.clone(), rt.clone(), me.to_owned());
    let path = p::paths::call(&api.workspace, call);
    std::sync::Arc::new(move || -> futures::future::BoxFuture<'static, _> {
        let (api, path, me) = (api.clone(), path.clone(), me.clone());
        // On the provider's runtime: its HTTP pool lives there.
        let answer = crate::runtime::run_on(&rt, async move {
            let k: CallKind = api.get(&path).await?;
            Ok(role_in(&k, &me))
        });
        Box::pin(async move {
            answer
                .await
                .unwrap_or_else(|| Err(domain::ProviderError::Network("the read ended".into())))
        })
    })
}

/// The kind of the call in a `call_started` or `call_updated` frame's text
/// (the typed `Call` does not keep it).
pub fn frame_call_kind(text: &str) -> CallKind {
    serde_json::from_str::<FrameCall>(text)
        .map(|f| f.call)
        .unwrap_or_default()
}

// ------------------------------------------------------------------ frames

/// The webinar's ephemeral frames (§9.5.5).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type")]
enum Frame {
    #[serde(rename = "call_audience")]
    Audience {
        call: String,
        #[serde(default)]
        attendees: u32,
        #[serde(default)]
        hands: u32,
    },
    #[serde(rename = "call_role")]
    Role {
        call: String,
        user: String,
        role: String,
        #[serde(default)]
        by: Option<String>,
    },
    #[serde(rename = "call_hand")]
    Hand {
        call: String,
        user: String,
        #[serde(default)]
        hand: bool,
    },
    #[serde(rename = "call_question")]
    Question {
        call: String,
        question: WireQuestion,
    },
    #[serde(rename = "call_question_votes")]
    QuestionVotes {
        call: String,
        #[serde(default)]
        votes: HashMap<String, u32>,
    },
    #[serde(rename = "call_reactions")]
    Reactions {
        call: String,
        #[serde(default)]
        counts: HashMap<String, u32>,
    },
}

/// The frame types [`signal`] reads.
pub const FRAME_TYPES: [&str; 6] = [
    "call_audience",
    "call_role",
    "call_hand",
    "call_question",
    "call_question_votes",
    "call_reactions",
];

/// A webinar frame as `(call id, signal)`; `None` for any other frame (or a
/// malformed one, or a role this version does not know).
pub fn signal(v: &serde_json::Value) -> Option<(String, CallSignal)> {
    let t = v.get("type")?.as_str()?;
    if !FRAME_TYPES.contains(&t) {
        return None;
    }
    let f: Frame = serde_json::from_value(v.clone()).ok()?;
    Some(match f {
        Frame::Audience {
            call,
            attendees,
            hands,
        } => (call, CallSignal::Audience { attendees, hands }),
        Frame::Role {
            call,
            user,
            role: r,
            by,
        } => (
            call,
            CallSignal::Role {
                user: user.into(),
                role: role(&r)?,
                by: by.map(Into::into),
            },
        ),
        Frame::Hand { call, user, hand } => (
            call,
            CallSignal::Hand {
                user: user.into(),
                up: hand,
            },
        ),
        Frame::Question { call, question } => (call, CallSignal::Question(question.into())),
        Frame::QuestionVotes { call, votes } => (call, CallSignal::QuestionVotes(votes)),
        Frame::Reactions { call, counts } => (call, CallSignal::Reactions(counts)),
    })
}

/// The `identity_key` a webinar's `call_e2ee_key_package` frame carries
/// (base64url), decoded.
pub fn key_package_identity(v: &serde_json::Value) -> Option<Vec<u8>> {
    v.get("identity_key")?.as_str().and_then(crate::e2ee::unb64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_frame_says_whether_the_call_is_a_webinar() {
        let k = frame_call_kind(
            r#"{"type":"call_updated","seq":3,"call":{"id":"c1","conversation":"C1","kind":"webinar","webinar":{"roles":{"u1":"host"},"attendees":12,"hands":2,"qa":true}}}"#,
        );
        assert_eq!(
            live_call_webinar(&k),
            Some(domain::LiveCallWebinar {
                attendees: 12,
                hands: 2,
                qa: true,
                hosts: vec![domain::UserId("u1".into())],
            })
        );
        let k = frame_call_kind(r#"{"type":"call_updated","call":{"id":"c1","kind":"meeting"}}"#);
        assert_eq!(live_call_webinar(&k), None);
        assert_eq!(live_call_webinar(&frame_call_kind("not json")), None);
    }

    #[test]
    fn removing_a_guest_names_the_guest_route() {
        assert!(remove_path("w1", "c1", "guest:g7").ends_with("/calls/c1/guests/g7"));
        assert!(remove_path("w1", "c1", "u2").ends_with("/calls/c1/participants/u2"));
    }

    #[test]
    fn a_start_body_carries_the_webinar_object() {
        let call = p::StartCall::default();
        let w = domain::WebinarStart {
            name: None,
            panelists: vec![domain::UserId("u2".into())],
            hosts: vec![],
            qa: false,
        };
        let body = StartBody {
            call: &call,
            webinar: Some((&w).into()),
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            json!({"webinar": {"panelists": ["u2"], "qa": false}})
        );
        let plain = StartBody {
            call: &call,
            webinar: None,
        };
        assert_eq!(serde_json::to_value(&plain).unwrap(), json!({}));
    }

    fn answer(extra_call: serde_json::Value, role: Option<&str>) -> serde_json::Value {
        let mut call = json!({"id": "k1", "conversation": "c1"});
        for (k, v) in extra_call.as_object().unwrap() {
            call[k] = v.clone();
        }
        let mut join = json!({"transports": []});
        if let Some(r) = role {
            join["role"] = json!(r);
        }
        json!({"call": call, "join": join})
    }

    #[test]
    fn the_join_role_and_the_call_kind_are_read() {
        let (r, kind, role) = start_answer(answer(
            json!({"kind": "webinar", "webinar": {"roles": {"u1": "host"}, "attendees": 4, "hands": 1, "qa": true}}),
            Some("attendee"),
        ))
        .unwrap();
        assert_eq!(r.call.id, "k1");
        assert!(kind.is_webinar());
        let w = kind.webinar.unwrap();
        assert_eq!((w.attendees, w.hands, w.qa), (4, 1, true));
        assert_eq!(w.roles["u1"], "host");
        assert_eq!(role, CallRole::Attendee);
        // A meeting: every person a panelist.
        let (_, kind, role) =
            start_answer(answer(json!({"kind": "meeting"}), Some("panelist"))).unwrap();
        assert!(!kind.is_webinar());
        assert_eq!(role, CallRole::Panelist);
    }

    #[test]
    fn frames_become_signals() {
        let s = |v: serde_json::Value| signal(&v);
        assert_eq!(
            s(
                json!({"type": "call_audience", "call": "k1", "conversation": "c1", "attendees": 7, "hands": 2})
            ),
            Some((
                "k1".into(),
                CallSignal::Audience {
                    attendees: 7,
                    hands: 2
                }
            ))
        );
        assert_eq!(
            s(
                json!({"type": "call_role", "call": "k1", "user": "u3", "role": "panelist", "by": "u1"})
            ),
            Some((
                "k1".into(),
                CallSignal::Role {
                    user: "u3".into(),
                    role: CallRole::Panelist,
                    by: Some("u1".into())
                }
            ))
        );
        assert_eq!(
            s(
                json!({"type": "call_hand", "call": "k1", "user": "guest:g1", "hand": true, "ts": 5})
            ),
            Some((
                "k1".into(),
                CallSignal::Hand {
                    user: "guest:g1".into(),
                    up: true
                }
            ))
        );
        let q = s(json!({"type": "call_question", "call": "k1", "question": {
            "id": "q1", "text": "Why?", "author": "u9", "anonymous": true, "ts": 11,
            "votes": 2, "state": "answered"
        }}));
        let Some((_, CallSignal::Question(q))) = q else {
            panic!("{q:?}")
        };
        assert_eq!(q.author, None, "an anonymous question names nobody");
        assert_eq!(q.state, CallQuestionState::Answered);
        assert_eq!((q.votes, q.ts, q.deleted), (2, 11, false));
        let gone = s(json!({"type": "call_question", "call": "k1", "question": {
            "id": "q1", "text": "", "anonymous": false, "ts": 11, "votes": 0, "state": "open", "deleted": true
        }}));
        assert!(matches!(gone, Some((_, CallSignal::Question(q))) if q.deleted));
        assert_eq!(
            s(json!({"type": "call_question_votes", "call": "k1", "votes": {"q1": 3}})),
            Some((
                "k1".into(),
                CallSignal::QuestionVotes(HashMap::from([("q1".into(), 3)]))
            ))
        );
        assert_eq!(
            s(json!({"type": "call_reactions", "call": "k1", "counts": {"🎉": 40}, "ts": 9})),
            Some((
                "k1".into(),
                CallSignal::Reactions(HashMap::from([("🎉".into(), 40)]))
            ))
        );
        // Other frames, a role this version does not know, a broken frame.
        assert_eq!(
            s(json!({"type": "typing", "conversation": "c1", "user": "u1"})),
            None
        );
        assert_eq!(
            s(json!({"type": "call_role", "call": "k1", "user": "u3", "role": "king"})),
            None
        );
        assert_eq!(s(json!({"type": "call_audience"})), None);
    }

    #[test]
    fn attendee_pages_name_guests_as_the_call_does() {
        let a: Attendees = serde_json::from_value(json!({
            "items": [
                {"user": "u2", "display_name": "Bea", "guest": false, "hand": true, "hand_ts": 5, "joined": 1},
                {"user": "g7", "display_name": "Visitor", "guest": true, "hand": false, "joined": 2},
                {"user": "guest:g8", "display_name": "Other", "guest": true, "hand": false, "joined": 3}
            ],
            "next_cursor": "abc"
        }))
        .unwrap();
        let page: CallAttendeePage = a.into();
        let users: Vec<&str> = page.items.iter().map(|i| i.user.as_str()).collect();
        assert_eq!(users, ["u2", "guest:g7", "guest:g8"]);
        assert_eq!(page.items[0].hand_ts, Some(5));
        assert_eq!(page.next_cursor.as_deref(), Some("abc"));
    }

    #[test]
    fn route_paths() {
        assert_eq!(
            role_path("w1", "k1", "guest:g1"),
            format!("{}/roles/guest%3Ag1", p::paths::call("w1", "k1"))
        );
        assert_eq!(
            attendees_path("w1", "k1", Some("c/2"), 200),
            format!(
                "{}/attendees?limit=200&cursor=c%2F2",
                p::paths::call("w1", "k1")
            )
        );
        assert!(vote_path("w1", "k1", "q1").ends_with("/calls/k1/questions/q1/vote"));
        assert_eq!(
            serde_json::to_value(PostQuestion {
                text: "Hi",
                anonymous: false
            })
            .unwrap(),
            json!({"text": "Hi"})
        );
    }

    #[test]
    fn a_persons_role_is_read_from_the_call() {
        let k: CallKind = serde_json::from_value(json!({
            "id": "k1", "kind": "webinar",
            "webinar": {"roles": {"u1": "host", "u2": "panelist", "u4": "king"}}
        }))
        .unwrap();
        assert_eq!(role_in(&k, "u1"), Some(CallRole::Host));
        assert_eq!(role_in(&k, "u2"), Some(CallRole::Panelist));
        assert_eq!(role_in(&k, "u3"), Some(CallRole::Attendee));
        assert_eq!(
            role_in(&k, "u4"),
            Some(CallRole::Attendee),
            "an unknown role sends nothing"
        );
        let k: CallKind = serde_json::from_value(json!({"id": "k1", "kind": "meeting"})).unwrap();
        assert_eq!(role_in(&k, "u1"), None);
    }

    #[test]
    fn a_key_package_frame_carries_its_identity_key() {
        let k = crate::e2ee::b64(&[1, 2, 3]);
        assert_eq!(
            key_package_identity(&json!({"type": "call_e2ee_key_package", "identity_key": k})),
            Some(vec![1, 2, 3])
        );
        assert_eq!(
            key_package_identity(&json!({"type": "call_e2ee_key_package"})),
            None
        );
    }

    #[tokio::test]
    async fn the_router_hands_webinar_frames_to_the_call_and_the_audience_to_its_keys() {
        let router = crate::e2ee::KeyRouter::default();
        let mut keys = router.subscribe();
        let who = crate::signals::Follower {
            call: "k1".into(),
            me: "u3".into(),
            read: std::sync::Arc::new(|| -> futures::future::BoxFuture<'static, _> {
                Box::pin(futures::future::pending())
            }),
            rt: std::sync::Arc::new(tokio::runtime::Handle::current()),
        };
        let mut signals = crate::signals::signals_of(who, router.subscribe_signals());
        let frame = |v: serde_json::Value| {
            let raw = v.to_string();
            let e: p::Ephemeral = serde_json::from_str(&raw).unwrap();
            router.ephemeral(&e, &raw);
        };
        frame(
            json!({"type": "call_audience", "call": "k2", "conversation": "c1", "attendees": 1, "hands": 0}),
        );
        frame(
            json!({"type": "call_audience", "call": "k1", "conversation": "c1", "attendees": 2, "hands": 1}),
        );
        frame(
            json!({"type": "call_e2ee_key_package", "call": "k1", "user": "u5", "device": "d5",
            "key_package": crate::e2ee::b64(b"kp"), "identity_key": crate::e2ee::b64(b"id")}),
        );
        use futures::StreamExt;
        assert_eq!(
            signals.next().await,
            Some(CallSignal::Audience {
                attendees: 2,
                hands: 1
            }),
            "another call's frame is not this call's"
        );
        let got: Vec<(String, domain::CallKeyEvent)> = vec![
            keys.recv().await.unwrap(),
            keys.recv().await.unwrap(),
            keys.recv().await.unwrap(),
        ];
        assert_eq!(got[0], ("k2".into(), domain::CallKeyEvent::Audience));
        assert_eq!(got[1], ("k1".into(), domain::CallKeyEvent::Audience));
        assert_eq!(
            got[2],
            (
                "k1".into(),
                domain::CallKeyEvent::KeyPackage {
                    user: "u5".into(),
                    device: "d5".into(),
                    key_package: b"kp".to_vec(),
                    identity_key: Some(b"id".to_vec()),
                }
            )
        );
    }
}
