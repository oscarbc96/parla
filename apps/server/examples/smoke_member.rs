//! The member device of the guest call smoke test (`mise run
//! server:guest-page-smoke`; design doc docs/specs/2026-11-27-call-e2ee-design.md,
//! "D"): a real MLS client on `parla_call_crypto` that starts an encrypted call
//! over the server's HTTP routes and event socket, creates its group, admits
//! guests' key packages with commits and Welcomes (it is the committer of
//! D 5.3), removes devices that leave the roster, and listens on the relay to
//! decrypt what the guests send. Development tooling only; it is an example of
//! `parla_server` so it builds with the server's own dev-dependencies.
//!
//! Usage: `smoke_member <base-url> <token> [--plain]`; `--plain` starts a call
//! without end-to-end encryption (no group, no relay connection), the baseline
//! of the smoke test's processor numbers. Writes one JSON object per line on
//! stdout (`ready`, `epoch`, `stats`, `probe`, `left`, `error`) and takes
//! commands on stdin, one per line:
//!
//! - `stats`: frames opened and refused per sender and media kind;
//! - `probe`: sends one plain audio packet (the relay must drop it) and one
//!   sealed audio packet with a bit flipped (the relay forwards it, every
//!   receiver must refuse it);
//! - `leave`: leaves the call and exits.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use parla_call_crypto::{
    CallContext, CallGroup, ClearFields, DeviceKey, HeartbeatFlags, Identity, KeyStore, MediaKind,
    SUITE_NAME, SenderKey, Stream,
};
use protobuf::{Message as _, MessageField};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{AudioMetadata, MediaPacket};
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

/// The committer's batching wait (D 5.3).
const BATCH: Duration = Duration::from_millis(200);

type Res<T> = Result<T, String>;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Res<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|e| format!("base64: {e}"))
}

fn say(v: Value) {
    println!("{v}");
}

struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Api {
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Res<(u16, Value)> {
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let r = req
            .send()
            .await
            .map_err(|e| format!("{method} {path}: {e}"))?;
        let status = r.status().as_u16();
        let text = r.text().await.map_err(|e| e.to_string())?;
        let v = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        Ok((status, v))
    }

    async fn ok(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Res<Value> {
        let (s, v) = self.call(method.clone(), path, body).await?;
        if s >= 300 {
            return Err(format!("{method} {path}: {s} {v}"));
        }
        Ok(v)
    }
}

/// The clear fields of a media packet stamped as `sender`, as the guest page
/// maps them (the guest call logic's frame encryption glue).
fn clear_fields<'a>(sender: &'a [u8], p: &'a MediaPacket) -> Option<ClearFields<'a>> {
    let kind = MediaKind::from_proto(p.media_type.value())?;
    let audio = p.audio_metadata.as_ref();
    let video = p.video_metadata.as_ref();
    let hb = p.heartbeat_metadata.as_ref();
    Some(ClearFields {
        media_type: kind,
        key_frame: p.frame_type == "key",
        timestamp: p.timestamp,
        duration: p.duration,
        sequence: match kind {
            MediaKind::Audio => audio.map_or(0, |a| a.sequence),
            MediaKind::Video | MediaKind::Screen => video.map_or(0, |v| v.sequence),
            MediaKind::Heartbeat | MediaKind::Control => 0,
        },
        video_codec: match video {
            Some(v) => u8::try_from(v.codec.value()).ok()?,
            None => 0,
        },
        audio_format: audio.map_or("", |a| a.audio_format.as_str()),
        audio_channels: audio
            .map_or(Some(0), |a| u16::try_from(a.audio_number_of_channels).ok())?,
        audio_frames: audio.map_or(Some(0), |a| u16::try_from(a.audio_number_of_frames).ok())?,
        user_id: sender,
        heartbeat: hb.map_or(HeartbeatFlags::default(), |h| HeartbeatFlags {
            video: h.video_enabled,
            audio: h.audio_enabled,
            screen: h.screen_enabled,
            speaking: h.is_speaking,
        }),
    })
}

/// Frames this device opened and refused, per sender and kind.
#[derive(Default)]
struct Stats(BTreeMap<String, BTreeMap<&'static str, (u64, u64)>>);

impl Stats {
    fn note(&mut self, sender: &str, kind: &'static str, ok: bool) {
        let e = self
            .0
            .entry(sender.to_owned())
            .or_default()
            .entry(kind)
            .or_default();
        if ok {
            e.0 += 1;
        } else {
            e.1 += 1;
        }
    }

    fn json(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (sender, kinds) in &self.0 {
            let mut m = serde_json::Map::new();
            for (k, (ok, bad)) in kinds {
                m.insert((*k).into(), json!({ "opened": ok, "refused": bad }));
            }
            out.insert(sender.clone(), Value::Object(m));
        }
        Value::Object(out)
    }
}

struct Member {
    api: Api,
    ws: String,
    call: String,
    group: CallGroup,
    store: KeyStore,
    audio: Option<SenderKey>,
    t0: Instant,
}

impl Member {
    fn now(&self) -> Duration {
        self.t0.elapsed()
    }

    /// After every epoch change: keys for the media, and the code to compare.
    fn entered(&mut self) {
        match self.group.epoch_keys() {
            Ok(mut keys) => {
                self.audio = keys.take_sender(Stream::Audio);
                let now = self.now();
                if let Err(e) = self.store.install(keys, now) {
                    say(json!({ "event": "error", "error": format!("install: {e}") }));
                }
            }
            Err(e) => say(json!({ "event": "error", "error": format!("epoch keys: {e}") })),
        }
        say(json!({
            "event": "epoch",
            "epoch": self.group.epoch(),
            "safety": self.group.safety_code().digits,
            "members": self.group.member_count(),
        }));
    }

    fn path(&self, rest: &str) -> String {
        format!("/v1/workspaces/{}/calls/{}{rest}", self.ws, self.call)
    }

    /// Posts a staged commit; on `409` drops it and applies what won.
    async fn post(
        &mut self,
        commit: parla_call_crypto::Commit,
        welcome_to: Vec<String>,
    ) -> Res<bool> {
        let mut body = json!({ "epoch": commit.epoch, "commit": b64(&commit.commit) });
        if let Some(w) = &commit.welcome {
            body["welcome"] = json!(b64(w));
            body["welcome_to"] = json!(welcome_to);
        }
        let (s, v) = self
            .api
            .call(
                reqwest::Method::POST,
                &self.path("/e2ee/commits"),
                Some(body),
            )
            .await?;
        match s {
            204 => {
                self.group.confirm_commit().map_err(|e| e.to_string())?;
                self.entered();
                Ok(true)
            }
            409 => {
                self.group.discard_commit().map_err(|e| e.to_string())?;
                self.catch_up().await?;
                Ok(false)
            }
            _ => Err(format!("commit: {s} {v}")),
        }
    }

    async fn catch_up(&mut self) -> Res<()> {
        let after = self.group.epoch();
        let page = self
            .api
            .ok(
                reqwest::Method::GET,
                &self.path(&format!("/e2ee/commits?after={after}")),
                None,
            )
            .await?;
        for c in page["commits"].as_array().cloned().unwrap_or_default() {
            if c["epoch"].as_u64() == Some(self.group.epoch()) {
                let bytes = unb64(c["commit"].as_str().unwrap_or_default())?;
                self.group
                    .process_commit(&bytes)
                    .map_err(|e| e.to_string())?;
                self.entered();
            }
        }
        Ok(())
    }

    /// Adds the waiting key packages (`(device, bytes)`), removing first any
    /// leaf of the same identity (a device or guest that joins again; openmls
    /// refuses a second leaf with the same signature key).
    async fn admit(&mut self, waiting: Vec<(String, Vec<u8>)>) -> Res<()> {
        let mut kps = vec![];
        let mut to = vec![];
        let mut stale = vec![];
        for (device, kp) in waiting {
            let (identity, _) = match CallGroup::validate_key_package(&kp) {
                Ok(v) => v,
                Err(e) => {
                    say(
                        json!({ "event": "error", "error": format!("key package of {device}: {e}") }),
                    );
                    continue;
                }
            };
            for l in self.group.roster() {
                if l.identity == identity && l.leaf != self.group.own_leaf() {
                    stale.push(l.leaf);
                }
            }
            kps.push(kp);
            to.push(device);
        }
        if !stale.is_empty() {
            loop {
                let c = self
                    .group
                    .commit_remove(&stale)
                    .map_err(|e| e.to_string())?;
                if self.post(c, vec![]).await? {
                    break;
                }
            }
        }
        if kps.is_empty() {
            return Ok(());
        }
        loop {
            let c = self.group.commit_add(&kps).map_err(|e| e.to_string())?;
            if self.post(c, to.clone()).await? {
                return Ok(());
            }
        }
    }

    /// Removes guest leaves that are no longer on the call's roster.
    async fn prune(&mut self) -> Res<()> {
        let call = self
            .api
            .ok(reqwest::Method::GET, &self.path(""), None)
            .await?;
        let call = if call["call"].is_object() {
            call["call"].clone()
        } else {
            call
        };
        let on: Vec<String> = call["roster"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|r| r["device"].as_str().map(str::to_owned))
            .collect();
        let gone: Vec<u32> = self
            .group
            .roster()
            .into_iter()
            .filter(|l| l.identity.is_guest() && !on.contains(&l.identity.to_string()))
            .map(|l| l.leaf)
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        loop {
            let c = self.group.commit_remove(&gone).map_err(|e| e.to_string())?;
            if self.post(c, vec![]).await? {
                return Ok(());
            }
        }
    }

    fn sealed_probe(&mut self, user: &str) -> Option<Vec<u8>> {
        let mut m = MediaPacket {
            media_type: MediaType::AUDIO.into(),
            frame_type: "key".into(),
            timestamp: 1.0,
            duration: 20.0,
            audio_metadata: MessageField::some(AudioMetadata {
                audio_format: "opus".into(),
                audio_number_of_channels: 1,
                audio_number_of_frames: 960,
                sequence: 1,
                ..Default::default()
            }),
            ..Default::default()
        };
        let clear = clear_fields(user.as_bytes(), &m)?;
        let mut data = self.audio.as_mut()?.seal(&clear, b"probe").ok()?;
        // One bit of the tag flipped: a frame the relay cannot tell from a
        // good one, which every receiver must refuse.
        let last = data.len() - 1;
        data[last] ^= 1;
        m.data = data;
        m.write_to_bytes().ok()
    }
}

fn wrap(user: &str, media: Vec<u8>) -> Vec<u8> {
    PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: user.as_bytes().to_vec(),
        data: media,
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap_or_default()
}

/// Every string field named `type` in `v`, recursively.
fn types(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            if let Some(t) = o.get("type").and_then(Value::as_str) {
                out.push(t.to_owned());
            }
            for x in o.values() {
                types(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| types(x, out)),
        _ => {}
    }
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        say(json!({ "event": "error", "error": e }));
        std::process::exit(1);
    }
}

async fn run() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let (Some(base), Some(token)) = (args.next(), args.next()) else {
        return Err("usage: smoke_member <base-url> <token> [--plain]".into());
    };
    let plain = args.next().as_deref() == Some("--plain");
    let base = base.trim_end_matches('/').to_owned();
    let api = Api {
        http: reqwest::Client::new(),
        base: base.clone(),
        token: token.clone(),
    };
    use reqwest::Method as M;

    // The call context (D 5.2): the organisation and the server as discovery
    // names them, and the call.
    let disco = api.ok(M::GET, "/.well-known/parla", None).await?;
    let org = disco["organisation"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let server_url = disco["api_url"]
        .as_str()
        .unwrap_or(&base)
        .trim_end_matches('/')
        .to_owned();

    let device = DeviceKey::generate().map_err(|e| e.to_string())?;
    api.ok(
        M::PUT,
        "/v1/devices/current/call-identity",
        Some(json!({ "public_key": b64(&device.public_key()) })),
    )
    .await?;
    let session = api.ok(M::GET, "/v1/session", None).await?;
    let user = session["user"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let device_id = session["device_id"].as_str().unwrap_or_default().to_owned();
    let ws = session["workspaces"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let boot = api
        .ok(M::GET, &format!("/v1/workspaces/{ws}/bootstrap"), None)
        .await?;
    let general = boot["conversations"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["name"] == "general"))
        .and_then(|c| c["id"].as_str())
        .ok_or("no general conversation")?
        .to_owned();
    let started = api
        .ok(
            M::POST,
            &format!("/v1/workspaces/{ws}/conversations/{general}/calls"),
            Some(if plain {
                json!({})
            } else {
                json!({ "e2ee": { "suite": SUITE_NAME, "create": true } })
            }),
        )
        .await?;
    let call = started["call"]["id"]
        .as_str()
        .ok_or("no call id")?
        .to_owned();
    if plain {
        let link = api
            .ok(
                M::POST,
                &format!("/v1/workspaces/{ws}/calls/{call}/guest-links"),
                None,
            )
            .await?;
        say(
            json!({ "event": "ready", "call": call, "workspace": ws, "link": link["url"], "user": user, "plain": true }),
        );
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) && line.trim() != "leave" {
            line.clear();
        }
        api.ok(
            M::POST,
            &format!("/v1/workspaces/{ws}/calls/{call}/leave"),
            None,
        )
        .await?;
        say(json!({ "event": "left" }));
        return Ok(());
    }
    let group_id = unb64(
        started["join"]["e2ee"]["group_id"]
            .as_str()
            .ok_or("no e2ee group")?,
    )?;
    let identity = Identity::member(&user, &device_id).map_err(|e| e.to_string())?;
    let context = CallContext {
        org_id: org,
        call_id: call.clone(),
        server_url,
    };
    let group =
        CallGroup::create(&device, identity, &group_id, &context).map_err(|e| e.to_string())?;
    let mut me = Member {
        api,
        ws: ws.clone(),
        call: call.clone(),
        group,
        store: KeyStore::new(),
        audio: None,
        t0: Instant::now(),
    };
    me.api
        .ok(
            M::POST,
            &me.path("/e2ee/group"),
            Some(json!({ "group_id": b64(&group_id) })),
        )
        .await?;
    let link = me.api.ok(M::POST, &me.path("/guest-links"), None).await?;

    // The relay, as this member (WebSocket, ticket in the address).
    let transport = started["join"]["transports"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["kind"] == "websocket"))
        .cloned()
        .ok_or("no websocket transport")?;
    let media_url = format!(
        "{}{}ticket={}",
        transport["url"].as_str().unwrap_or_default(),
        if transport["url"].as_str().unwrap_or_default().contains('?') {
            "&"
        } else {
            "?"
        },
        transport["ticket"].as_str().unwrap_or_default()
    );
    let (mut media, _) = tokio_tungstenite::connect_async(media_url.as_str())
        .await
        .map_err(|e| format!("media: {e}"))?;

    // The event socket, for key packages, commits and roster changes.
    let mut req = format!(
        "{}/v1/workspaces/{ws}/events?after=0",
        base.replacen("http", "ws", 1)
    )
    .into_client_request()
    .map_err(|e| e.to_string())?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| e.to_string())?,
    );
    let (mut events, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| format!("events: {e}"))?;

    me.entered();
    say(json!({
        "event": "ready",
        "call": call,
        "workspace": ws,
        "link": link["url"],
        "user": user,
    }));

    let (cmd_tx, mut commands) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            let _ = cmd_tx.send(line.trim().to_owned());
            line.clear();
        }
        let _ = cmd_tx.send("leave".into());
    });

    let mut stats = Stats::default();
    let mut waiting: VecDeque<(String, Vec<u8>)> = VecDeque::new();
    let mut batch_at: Option<tokio::time::Instant> = None;
    loop {
        let deadline = batch_at;
        let batch = async move {
            match deadline {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = batch => {
                batch_at = None;
                let kps: Vec<_> = waiting.drain(..).collect();
                me.admit(kps).await?;
            }
            cmd = commands.recv() => match cmd.as_deref() {
                Some("stats") => say(json!({ "event": "stats", "senders": stats.json() })),
                Some("probe") => {
                    let plain = MediaPacket {
                        media_type: MediaType::AUDIO.into(),
                        data: b"readable opus".to_vec(),
                        ..Default::default()
                    };
                    let plain = wrap(&user, plain.write_to_bytes().unwrap_or_default());
                    media.send(Message::Binary(plain.into())).await.map_err(|e| e.to_string())?;
                    let sealed = me.sealed_probe(&user).ok_or("nothing to seal with")?;
                    media
                        .send(Message::Binary(wrap(&user, sealed).into()))
                        .await
                        .map_err(|e| e.to_string())?;
                    say(json!({ "event": "probe", "sent": ["plain", "bit-flipped"] }));
                }
                Some("leave") | None => {
                    me.api.ok(M::POST, &me.path("/leave"), None).await?;
                    say(json!({ "event": "left" }));
                    return Ok(());
                }
                Some(other) => say(json!({ "event": "error", "error": format!("unknown command {other}") })),
            },
            m = media.next() => match m {
                Some(Ok(Message::Binary(b))) => {
                    let Ok(w) = PacketWrapper::parse_from_bytes(&b) else { continue };
                    if w.packet_type.enum_value() != Ok(PacketType::MEDIA) {
                        continue;
                    }
                    let Ok(p) = MediaPacket::parse_from_bytes(&w.data) else { continue };
                    let kind = match p.media_type.enum_value() {
                        Ok(MediaType::AUDIO) => "audio",
                        Ok(MediaType::VIDEO) => "video",
                        Ok(MediaType::SCREEN) => "screen",
                        Ok(MediaType::HEARTBEAT) => "heartbeat",
                        _ => continue,
                    };
                    let sender = String::from_utf8_lossy(&w.user_id).into_owned();
                    let ok = clear_fields(&w.user_id, &p)
                        .is_some_and(|c| me.store.open(&c, &p.data, me.t0.elapsed()).is_ok());
                    stats.note(&sender, kind, ok);
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("media: {e}")),
                None => return Err("the relay closed the media socket".into()),
            },
            e = events.next() => match e {
                Some(Ok(Message::Text(t))) => {
                    let Ok(v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                    let mut ts = vec![];
                    types(&v, &mut ts);
                    if v["type"] == "call_e2ee_key_package" && v["call"] == call.as_str() {
                        let device = v["device"].as_str().unwrap_or_default().to_owned();
                        let kp = unb64(v["key_package"].as_str().unwrap_or_default())?;
                        waiting.retain(|(d, _)| *d != device);
                        waiting.push_back((device, kp));
                        batch_at.get_or_insert(tokio::time::Instant::now() + BATCH);
                    } else if v["type"] == "call_e2ee_commit" && v["call"] == call.as_str() {
                        if v["epoch"].as_u64() == Some(me.group.epoch()) {
                            let bytes = unb64(v["commit"].as_str().unwrap_or_default())?;
                            me.group.process_commit(&bytes).map_err(|e| e.to_string())?;
                            me.entered();
                        }
                    } else if ts.iter().any(|t| t == "call_guest_left" || t == "call_updated") {
                        me.prune().await?;
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    let _ = events.send(Message::Pong(p)).await;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("events: {e}")),
                None => return Err("the event socket closed".into()),
            },
        }
    }
}
