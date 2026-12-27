//! The call module's seam, without the browser: everything the glue
//! (`call_module`, wasm only) decides is here, so the host tests cover it.
//!
//! The module (`apps/web/call`, a separate wasm the app never links) speaks
//! HTTP-shaped JSON to its host: it asks for `claimGroup`, `sendKeyPackage`,
//! `sendCommit`, `commitsAfter` and `audience` with the bodies of the server's routes and
//! reads `{ status, body }` back. The app's provider speaks the neutral
//! `CallKeyDelivery`, so this file turns the module's requests into delivery
//! calls and the delivery's answers into the statuses and bodies the module's
//! own wire mapping (`native_call_member::wire`) reads, key events into the
//! frames it takes, the join into its config, and its state into reports.

use std::cell::{Cell, RefCell};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use domain::{
    CallKeyEvent, CallRole, CommitAnswer, CommitsAfter, GroupClaim, KeyFailure, OutgoingCommit,
    ProviderError, RelayCallJoin, RelayTransportKind,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::call::{CallId, CallReport, VideoTile};

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s).ok()
}

// ------------------------------------------------------------------ state

/// One remote device as the module's state lists it.
#[derive(Clone, Debug, Deserialize)]
pub struct PeerState {
    pub id: String,
    /// `ok`, `waiting` or `cant_decrypt`.
    #[serde(default)]
    pub keys: String,
    #[serde(default)]
    pub video: bool,
    /// The person behind the device (a user id), when the module knows it.
    #[serde(default)]
    pub user: Option<String>,
}

/// The module's state JSON (`onState`), the part the app reads. Fields it
/// does not know are the module's to add.
#[derive(Clone, Debug, Deserialize)]
pub struct ModuleState {
    /// The engine's phase: `idle`, `claiming`, `joining`, `active`, `failed`,
    /// `removed`, `left`.
    pub e2ee: String,
    /// `connecting`, `up`, `lost` or `failed`.
    pub media: String,
    #[serde(default)]
    pub mic: bool,
    #[serde(default)]
    pub camera: bool,
    #[serde(default)]
    pub rejoining: bool,
    #[serde(default)]
    pub failure: Option<String>,
    /// When Retry can work again, ms since 1970.
    #[serde(default)]
    pub retry_at_ms: Option<u64>,
    #[serde(default)]
    pub peers: Vec<PeerState>,
}

impl ModuleState {
    /// `None` for text that is not a state.
    pub fn parse(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }

    /// The tiles to draw: the peers sending video, and this device's own when
    /// its camera is on.
    pub fn video_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .peers
            .iter()
            .filter(|p| p.video)
            .map(|p| p.id.as_str())
            .collect();
        if self.camera {
            ids.insert(0, "self");
        }
        ids
    }

    /// The same tiles with whose camera each is: `self` has no user.
    pub fn video_tiles(&self) -> Vec<VideoTile> {
        let mut tiles: Vec<VideoTile> = self
            .peers
            .iter()
            .filter(|p| p.video)
            .map(|p| VideoTile {
                id: p.id.clone(),
                user: p.user.clone().filter(|u| !u.is_empty()),
            })
            .collect();
        if self.camera {
            tiles.insert(
                0,
                VideoTile {
                    id: "self".into(),
                    user: None,
                },
            );
        }
        tiles
    }
}

/// What the session is told, once, of the module's states.
pub struct Tracker {
    connected: bool,
    ended: bool,
    media: (bool, bool),
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

impl Tracker {
    pub fn new() -> Self {
        Self {
            connected: false,
            ended: false,
            // What the session assumes when the call connects.
            media: (true, false),
        }
    }

    /// The reports `s` makes, in order. A link that was lost and comes back
    /// (the module rejoins on its own) says nothing; a failure or an end is
    /// said once and nothing follows it.
    pub fn step(&mut self, s: &ModuleState) -> Vec<CallReport> {
        if self.ended {
            return Vec::new();
        }
        if matches!(s.e2ee.as_str(), "removed" | "left") {
            self.ended = true;
            return vec![CallReport::Ended];
        }
        if s.e2ee == "failed" || s.media == "failed" {
            self.ended = true;
            let why = s
                .failure
                .clone()
                .unwrap_or_else(|| format!("e2ee {} media {}", s.e2ee, s.media));
            return vec![CallReport::Failed(why)];
        }
        let mut out = Vec::new();
        if !self.connected && s.e2ee == "active" && s.media == "up" {
            self.connected = true;
            out.push(CallReport::Connected);
        }
        if self.connected && (s.mic, s.camera) != self.media {
            self.media = (s.mic, s.camera);
            out.push(CallReport::Media {
                mic: s.mic,
                camera: s.camera,
            });
        }
        out
    }
}

/// The module's `onState` of one call, on its way to the session. The call it
/// was made for is fixed; once closed (the call was left) whatever the
/// module still says is ignored. The sink is called with nothing borrowed, so
/// it may call back into the relay.
pub struct StateRelay {
    call: CallId,
    live: Cell<bool>,
    tracker: RefCell<Tracker>,
    sink: Box<dyn Fn(CallId, CallReport)>,
}

impl StateRelay {
    pub fn new(call: CallId, sink: Box<dyn Fn(CallId, CallReport)>) -> Self {
        Self {
            call,
            live: Cell::new(true),
            tracker: RefCell::new(Tracker::new()),
            sink,
        }
    }

    /// A state of the module. Returns it (for the video layout), or `None`
    /// when the call is over for the relay or the text is no state.
    pub fn on_state(&self, json: &str) -> Option<ModuleState> {
        if !self.live.get() {
            return None;
        }
        let state = ModuleState::parse(json)?;
        let reports = self.tracker.borrow_mut().step(&state);
        for r in reports {
            if !self.live.get() {
                break;
            }
            (self.sink)(self.call, r);
        }
        Some(state)
    }

    /// The module said the microphone or camera went off by itself.
    pub fn on_media(&self, mic: bool, camera: bool) {
        if self.live.get() {
            (self.sink)(self.call, CallReport::Media { mic, camera });
        }
    }

    /// The call is over: nothing more reaches the session.
    pub fn close(&self) {
        self.live.set(false);
    }

    pub fn call(&self) -> CallId {
        self.call
    }
}

// ----------------------------------------------------------------- ladder

/// What to do when the in-page call cannot run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// Open the provider's own live_call page in a new tab.
    Tab(String),
    /// Nothing to fall back to: the call fails.
    Failed,
}

/// The ladder's second rung: the provider's `live_call_url`, when it is a web
/// address (never a script, nor another app's scheme).
pub fn fallback(live_call_url: Option<String>) -> Fallback {
    match live_call_url {
        Some(u) if u.starts_with("https://") || u.starts_with("http://") => Fallback::Tab(u),
        _ => Fallback::Failed,
    }
}

// ---------------------------------------------------------------- answers

/// What the module reads back for a request: a status and a body, as the
/// server would have answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: String,
}

fn answer(status: u16, body: impl Into<String>) -> Answer {
    Answer {
        status,
        body: body.into(),
    }
}

fn error(status: u16, code: &str, detail: Value) -> Answer {
    answer(
        status,
        json!({ "error": { "code": code, "message": "", "detail": detail } }).to_string(),
    )
}

fn failed(f: KeyFailure) -> Answer {
    match f {
        // No usable answer: the module backs off and asks again.
        KeyFailure::Transient => answer(503, ""),
        KeyFailure::RateLimited { retry_after } => error(
            429,
            "rate_limited",
            json!({ "retry_after_s": retry_after.as_secs_f64() }),
        ),
        KeyFailure::Permanent => error(403, "forbidden", json!({})),
    }
}

/// `audience`: `200` with the attendees' user ids, as the module compares them
/// with the people behind the group's leaves.
pub fn audience_answer(r: Result<Vec<std::sync::Arc<str>>, ProviderError>) -> Answer {
    match r {
        Ok(ids) => {
            let ids: Vec<&str> = ids.iter().map(|u| &**u).collect();
            answer(200, json!(ids).to_string())
        }
        // The module keeps everybody and asks again.
        Err(_) => failed(KeyFailure::Transient),
    }
}

/// `claimGroup`: `204` created, `409` with the epoch when another device has it.
pub fn claim_answer(r: Result<GroupClaim, KeyFailure>) -> Answer {
    match r {
        Ok(GroupClaim::Created) => answer(204, ""),
        Ok(GroupClaim::Taken { epoch }) => error(409, "conflict", json!({ "epoch": epoch })),
        Err(f) => failed(f),
    }
}

/// `sendKeyPackage`: `202`.
pub fn key_package_answer(r: Result<(), KeyFailure>) -> Answer {
    match r {
        Ok(()) => answer(202, ""),
        Err(f) => failed(f),
    }
}

/// `sendCommit`: `204` accepted, `409` with the epoch for a lost race.
pub fn commit_answer(r: Result<CommitAnswer, KeyFailure>) -> Answer {
    match r {
        Ok(CommitAnswer::Accepted) => answer(204, ""),
        Ok(CommitAnswer::Moved { epoch }) => error(409, "conflict", json!({ "epoch": epoch })),
        Err(f) => failed(f),
    }
}

/// `commitsAfter`: `200` a page, `410` when the epoch is older than kept.
pub fn commits_answer(r: Result<CommitsAfter, KeyFailure>) -> Answer {
    match r {
        Ok(CommitsAfter::Commits(list)) => {
            let commits: Vec<Value> = list
                .iter()
                .map(|(epoch, bytes)| json!({ "epoch": epoch, "commit": b64(bytes) }))
                .collect();
            answer(200, json!({ "commits": commits }).to_string())
        }
        Ok(CommitsAfter::Page { group_id, commits }) => {
            let commits: Vec<Value> = commits
                .iter()
                .map(|(epoch, bytes)| json!({ "epoch": epoch, "commit": b64(bytes) }))
                .collect();
            answer(
                200,
                json!({ "commits": commits, "group_id": b64(&group_id) }).to_string(),
            )
        }
        Ok(CommitsAfter::Gone) => answer(410, ""),
        Err(f) => failed(f),
    }
}

/// The `claimGroup` body: the group id to claim and the one it replaces (a reset claim).
pub fn parse_claim(body: &str) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let v: Value = serde_json::from_str(body).ok()?;
    let group = unb64(v.get("group_id")?.as_str()?)?;
    let replaces = match v.get("replaces") {
        None | Some(Value::Null) => None,
        Some(r) => Some(unb64(r.as_str()?)?),
    };
    Some((group, replaces))
}

/// The key package of a `sendKeyPackage` body.
pub fn parse_key_package(body: &str) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_str(body).ok()?;
    unb64(v.get("key_package")?.as_str()?)
}

/// The commit of a `sendCommit` body.
pub fn parse_commit(body: &str) -> Option<OutgoingCommit> {
    let v: Value = serde_json::from_str(body).ok()?;
    let welcome = match v.get("welcome") {
        None | Some(Value::Null) => None,
        Some(w) => Some(unb64(w.as_str()?)?),
    };
    let welcome_to = match v.get("welcome_to") {
        None | Some(Value::Null) => Vec::new(),
        Some(list) => list
            .as_array()?
            .iter()
            .map(|d| d.as_str().map(std::sync::Arc::from))
            .collect::<Option<Vec<_>>>()?,
    };
    Some(OutgoingCommit {
        epoch: v.get("epoch")?.as_u64()?,
        commit: unb64(v.get("commit")?.as_str()?)?,
        welcome,
        welcome_to,
    })
}

// ----------------------------------------------------------------- events

/// What the module takes from the key events: the roster as JSON, or a frame
/// as the event socket would have delivered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Roster(String),
    KeyPackage(String),
    Commit(String),
    Welcome(String),
    GroupReset(String),
    Resync,
    /// A webinar's attendee list changed.
    Audience,
}

/// The frame of a key event of `call`.
pub fn event_frame(call: &str, ev: &CallKeyEvent) -> Frame {
    match ev {
        CallKeyEvent::Roster(devices) => Frame::Roster(
            Value::Array(
                devices
                    .iter()
                    .map(|d| {
                        let mut e = json!({ "user": &*d.user, "device": &*d.device });
                        if let Some(k) = &d.identity_key {
                            e["identity_key"] = json!(b64(k));
                        }
                        e
                    })
                    .collect(),
            )
            .to_string(),
        ),
        CallKeyEvent::KeyPackage {
            user,
            device,
            key_package,
            identity_key,
        } => {
            let mut f = json!({
                "type": "call_e2ee_key_package", "call": call,
                "device": &**device, "user": &**user, "key_package": b64(key_package),
            });
            if let Some(k) = identity_key {
                f["identity_key"] = json!(b64(k));
            }
            Frame::KeyPackage(f.to_string())
        }
        CallKeyEvent::Commit { epoch, commit } => Frame::Commit(
            json!({ "type": "call_e2ee_commit", "call": call, "epoch": epoch, "commit": b64(commit) })
                .to_string(),
        ),
        CallKeyEvent::Welcome { epoch, welcome } => Frame::Welcome(
            json!({ "type": "call_e2ee_welcome", "call": call, "epoch": epoch, "welcome": b64(welcome) })
                .to_string(),
        ),
        CallKeyEvent::GroupReset { group_id } => Frame::GroupReset(
            json!({ "type": "call_e2ee_group", "call": call, "group_id": b64(group_id) })
                .to_string(),
        ),
        CallKeyEvent::Resync => Frame::Resync,
        CallKeyEvent::Audience => Frame::Audience,
    }
}

// ----------------------------------------------------------------- config

/// A webinar role as the module names it (`cfg.role`, `setRole`).
pub fn role_name(role: CallRole) -> &'static str {
    match role {
        CallRole::Host => "host",
        CallRole::Panelist => "panelist",
        CallRole::Attendee => "attendee",
    }
}

fn transports(join: &RelayCallJoin) -> Vec<Value> {
    join.transports
        .iter()
        .map(|t| {
            let kind = match t.kind {
                RelayTransportKind::WebTransport => "webtransport",
                RelayTransportKind::WebSocket => "websocket",
            };
            json!({ "kind": kind, "url": &*t.url, "ticket": t.ticket.expose() })
        })
        .collect()
}

/// The module's `cfg` for `join`, without `deviceKey` and `mount` (the glue
/// adds those: the key crosses as bytes, never as JSON). `None` when the join
/// has no end-to-end encryption: a call is never joined in the clear.
///
/// `claim` is true for a group at epoch 0: this device asks to create it, and
/// the engine joins instead when another device was faster.
pub fn module_config(join: &RelayCallJoin) -> Option<Value> {
    let e = join.e2ee.as_ref()?;
    let roster: Vec<Value> = e
        .roster
        .iter()
        .map(|d| {
            let mut r = json!({ "user": &*d.user, "device": &*d.device });
            if let Some(k) = &d.identity_key {
                r["identity_key"] = json!(b64(k));
            }
            r
        })
        .collect();
    Some(json!({
        "call": &*join.call_id,
        "user": &*e.user_id,
        "device": &*e.device_id,
        "org": &*e.org_id,
        "serverUrl": &*e.server_url,
        "groupId": b64(&e.group_id),
        "claim": e.epoch == 0,
        "roster": roster,
        "transports": transports(join),
        "relayUser": &*join.user_id,
        "bitrateKbps": join.max_bitrate_kbps,
        // Null in a meeting. An attendee's device sends nothing.
        "role": e.webinar.map(role_name),
    }))
}

/// What `rejoin` answers: the fresh transports of a new join.
pub fn rejoin_body(join: &RelayCallJoin) -> Value {
    json!({ "transports": transports(join), "bitrateKbps": join.max_bitrate_kbps })
}

// ----------------------------------------------------------------- layout

/// Where the video goes inside a stage of `width` x `height` CSS pixels: one
/// row, `gap` apart, each tile at most `max_width` wide (a tile is letterboxed
/// by the page, so only its box is decided here). The module's `layout` takes
/// it as JSON; a tile not listed is hidden.
pub fn layout_json(ids: &[&str], width: f64, height: f64, gap: f64, max_width: f64) -> String {
    if ids.is_empty() || !(width > 0.0 && height > 0.0) {
        return "[]".into();
    }
    let n = ids.len() as f64;
    let w = ((width - gap * (n - 1.0)) / n).min(max_width);
    if w.is_nan() || w <= 0.0 {
        return "[]".into();
    }
    let tiles: Vec<Value> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            json!({
                "id": id,
                "x": i as f64 * (w + gap),
                "y": 0.0,
                "width": w,
                "height": height,
            })
        })
        .collect();
    Value::Array(tiles).to_string()
}
