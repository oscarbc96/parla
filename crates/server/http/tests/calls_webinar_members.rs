//! A webinar end to end (P 9.5.5): a host, a panelist and an attendee against this
//! server's routes, event sockets and relay, with real MLS groups and frame keys
//! (`call_crypto`, the clients' own crate). The attendee here is a tampered client: a
//! member of the group can derive a sending key and make a valid commit whatever a page
//! shows, so everything it must not do is tried and refused by the server.

use test_support as common;

use std::time::{Duration, Instant};

use base64::Engine;
use call_crypto::{
    CallContext, CallGroup, ClearFields, DeviceKey, HeartbeatFlags, Identity, KeyStore, MediaKind,
    PendingJoin, SUITE_NAME, SenderKey, Stream,
};
use common::http::{Client, Events, Got, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use protobuf::Message as _;
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::media::RelayConfig;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(v: &Value) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(v.as_str().expect("base64url"))
        .unwrap()
}

/// One person: their device's identity on the server, the event socket, and once in the
/// call the relay's socket and the frame keys.
struct Person {
    client: Client,
    device_id: String,
    key: DeviceKey,
    events: Events,
}

struct Member {
    who: Person,
    call: String,
    group: CallGroup,
    media: WsStream,
    keys: KeyStore,
    /// The key of the current epoch this device seals audio with. Everyone in the group can
    /// derive one, an attendee's client simply does not ask for it; this one does.
    sender: SenderKey,
    began: Instant,
}

/// The next frame of `ty`, skipping others.
async fn frame(e: &mut Events, ty: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        match e.next(Duration::from_secs(5)).await {
            Got::Frame(f) => {
                let v = serde_json::to_value(&f).unwrap();
                if v["type"] == ty {
                    return v;
                }
            }
            Got::Ping => {}
            other => panic!("no `{ty}` frame: {other:?}"),
        }
    }
    panic!("no `{ty}` frame");
}

/// Signs in, registers the device's call identity and opens the event socket.
async fn person(srv: &TestServer, handle: &str) -> Person {
    let client = srv.client(handle).await;
    let key = DeviceKey::generate().unwrap();
    client
        .put_json(
            "/v1/devices/current/call-identity",
            &json!({ "public_key": b64(&key.public_key()) }),
        )
        .await
        .expect(204);
    let session: Value = client.get("/v1/session").await.expect(200).json();
    Person {
        device_id: session["device_id"].as_str().unwrap().to_owned(),
        events: client.live().await,
        client,
        key,
    }
}

impl Person {
    fn identity(&self) -> Identity {
        Identity::member(&self.client.user_id, &self.device_id).unwrap()
    }
}

fn context(srv: &TestServer, call: &str) -> CallContext {
    CallContext {
        org_id: "org".into(),
        call_id: call.to_owned(),
        server_url: srv.base.clone(),
    }
}

async fn connect(joined: &Value) -> WsStream {
    let t = joined["join"]["transports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "websocket")
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(t["url"].as_str().unwrap())
        .await
        .unwrap();
    ws.send(Ws::Text(t["ticket"].as_str().unwrap().to_owned().into()))
        .await
        .unwrap();
    // The session id comes first: the session is in the room.
    let first = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("a first packet");
    assert!(matches!(first, Some(Ok(Ws::Binary(_)))), "{first:?}");
    ws
}

/// An audio packet with `data` as its sealed payload.
fn audio(user: &str, data: Vec<u8>) -> Vec<u8> {
    let media = MediaPacket {
        media_type: MediaType::AUDIO.into(),
        data,
        ..Default::default()
    };
    PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: user.as_bytes().to_vec(),
        data: media.write_to_bytes().unwrap(),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap()
}

/// The authenticated fields of the packets [`audio`] makes.
fn clear(user: &[u8]) -> ClearFields<'_> {
    ClearFields {
        media_type: MediaKind::Audio,
        key_frame: false,
        timestamp: 0.0,
        duration: 0.0,
        sequence: 0,
        video_codec: 0,
        audio_format: "",
        audio_channels: 0,
        audio_frames: 0,
        user_id: user,
        heartbeat: HeartbeatFlags::default(),
    }
}

impl Member {
    fn new(who: Person, call: &str, group: CallGroup, media: WsStream) -> Member {
        let began = Instant::now();
        let mut keys = KeyStore::new();
        let mut epoch = group.epoch_keys().unwrap();
        let sender = epoch.take_sender(Stream::Audio).unwrap();
        keys.install(epoch, began.elapsed()).unwrap();
        Member {
            who,
            call: call.to_owned(),
            group,
            media,
            keys,
            sender,
            began,
        }
    }

    fn path(&self, rest: &str) -> String {
        format!("/calls/{}{rest}", self.call)
    }

    fn user(&self) -> &str {
        &self.who.client.user_id
    }

    /// Takes the keys of the epoch the group just entered.
    fn new_epoch(&mut self) {
        let mut epoch = self.group.epoch_keys().unwrap();
        self.sender = epoch.take_sender(Stream::Audio).unwrap();
        self.keys.install(epoch, self.began.elapsed()).unwrap();
    }

    /// Adds the device of the next key package the server brings, as a committer does.
    async fn admit(&mut self, user: &str) {
        let f = frame(&mut self.who.events, "call_e2ee_key_package").await;
        assert_eq!(f["user"], user);
        let package = unb64(&f["key_package"]);
        let (identity, key) = CallGroup::validate_key_package(&package).unwrap();
        assert_eq!(
            identity.to_bytes(),
            format!("{user}/{}", f["device"].as_str().unwrap()).as_bytes()
        );
        // The stage has Bob's key from the roster; the server vouches for an attendee's.
        if !f["identity_key"].is_null() {
            assert_eq!(key, unb64(&f["identity_key"]));
        }
        let c = self.group.commit_add(&[package]).unwrap();
        self.who
            .client
            .wpost(
                &self.path("/e2ee/commits"),
                &json!({
                    "epoch": c.epoch,
                    "commit": b64(&c.commit),
                    "welcome": b64(&c.welcome.unwrap()),
                    "welcome_to": [f["device"]],
                }),
            )
            .await
            .expect(204);
        self.group.confirm_commit().unwrap();
        self.new_epoch();
    }

    /// Re-keys this device's leaf. True when the server took it.
    async fn rekey(&mut self) -> bool {
        let c = self.group.commit_update().unwrap();
        let r = self
            .who
            .client
            .wpost(
                &self.path("/e2ee/commits"),
                &json!({ "epoch": c.epoch, "commit": b64(&c.commit) }),
            )
            .await;
        if r.status == 204 {
            self.group.confirm_commit().unwrap();
            self.new_epoch();
            return true;
        }
        let e = r.expect_error(403, ErrorCode::Forbidden);
        assert_eq!(e.error.detail["role"], "attendee");
        self.group.discard_commit().unwrap();
        false
    }

    /// Applies the commit another device made in this epoch.
    async fn follow(&mut self) {
        loop {
            let f = frame(&mut self.who.events, "call_e2ee_commit").await;
            // An older one is what this device's own Welcome or commit already covers.
            if f["epoch"].as_u64().unwrap() == self.group.epoch() {
                self.group.process_commit(&unb64(&f["commit"])).unwrap();
                self.new_epoch();
                return;
            }
        }
    }

    /// Seals `words` with this device's key of the current epoch and sends them as audio.
    async fn say(&mut self, words: &[u8]) {
        let user = self.user().to_owned();
        let sealed = self.sender.seal(&clear(user.as_bytes()), words).unwrap();
        self.media
            .send(Ws::Binary(audio(&user, sealed).into()))
            .await
            .unwrap();
    }

    /// The audio that reaches this member until `words` do: who sent each, and what this
    /// member's keys open it to.
    async fn hears(&mut self, words: &[u8]) -> Vec<(String, Option<Vec<u8>>)> {
        let mut heard = vec![];
        loop {
            let m = tokio::time::timeout(Duration::from_secs(5), self.media.next())
                .await
                .unwrap_or_else(|_| panic!("the audio arrives; so far {heard:?}"))
                .expect("open")
                .expect("a message");
            let Ws::Binary(b) = m else { continue };
            let w = PacketWrapper::parse_from_bytes(&b).unwrap();
            if w.packet_type.enum_value() != Ok(PacketType::MEDIA) {
                continue;
            }
            let p = MediaPacket::parse_from_bytes(&w.data).unwrap();
            if p.media_type.enum_value() != Ok(MediaType::AUDIO) {
                continue;
            }
            let now = self.began.elapsed();
            let opened = self.keys.open(&clear(&w.user_id), &p.data, now).ok();
            let done = opened.as_deref() == Some(words);
            heard.push((String::from_utf8(w.user_id).unwrap(), opened));
            if done {
                return heard;
            }
        }
    }
}

/// Joins the call and asks for its group: the join answer and what waits for the Welcome.
async fn ask_in(p: &Person, call: &str) -> (Value, PendingJoin) {
    let joined = p
        .client
        .wpost(
            &format!("/calls/{call}/join"),
            &json!({ "e2ee": { "suite": SUITE_NAME } }),
        )
        .await
        .expect(200)
        .json();
    let (pending, package) = PendingJoin::new(&p.key, p.identity()).unwrap();
    p.client
        .wpost(
            &format!("/calls/{call}/e2ee/key-packages"),
            &json!({ "key_package": b64(&package) }),
        )
        .await
        .expect(202);
    (joined, pending)
}

/// Joins the group from the Welcome and connects the media.
async fn welcomed(
    srv: &TestServer,
    mut p: Person,
    call: &str,
    joined: &Value,
    pending: PendingJoin,
) -> Member {
    let f = frame(&mut p.events, "call_e2ee_welcome").await;
    let group = pending
        .join(
            &unb64(&f["welcome"]),
            &unb64(&joined["join"]["e2ee"]["group_id"]),
            &context(srv, call),
        )
        .unwrap();
    let media = connect(joined).await;
    Member::new(p, call, group, media)
}

async fn give_role(host: &Member, member: &mut Member, role: &str) {
    host.who
        .client
        .wput(
            &host.path(&format!("/roles/{}", member.user())),
            &json!({ "role": role }),
        )
        .await
        .expect(204);
    let f = frame(&mut member.who.events, "call_role").await;
    assert_eq!(f["role"], role);
    // A client whose event socket missed that frame reads the role from the call.
    let v: Value = member
        .who
        .client
        .wget(&member.path(""))
        .await
        .expect(200)
        .json();
    let on_stage = v["webinar"]["roles"][member.user()].as_str();
    assert_eq!(on_stage.unwrap_or("attendee"), role);
}

/// The attendee sends well sealed audio anyway: the relay counts it as refused, and the
/// panelist gets nothing of it before the host's next words.
async fn refused(
    srv: &TestServer,
    host: &mut Member,
    panelist: &mut Member,
    attendee: &mut Member,
    fence: &[u8],
) {
    let relay = srv.state.features.relay().unwrap();
    let before = relay.stats().no_right;
    attendee.say(b"from the audience").await;
    let end = Instant::now() + Duration::from_secs(5);
    while relay.stats().no_right == before {
        assert!(Instant::now() < end, "{:?}", relay.stats());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    host.say(fence).await;
    let heard = panelist.hears(fence).await;
    assert!(
        heard.iter().all(|(who, _)| who != attendee.user()),
        "nothing of the attendee arrives: {heard:?}"
    );
    // The attendee goes on hearing the stage.
    attendee.hears(fence).await;
}

#[tokio::test]
async fn a_member_sends_only_while_on_the_stage_whatever_their_client_does() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| {
            c.relay = Some(RelayConfig::default());
            c.web_client = Some(common::call_client());
        }),
        ..Opts::default()
    })
    .await;
    let alice = person(&srv, "alice").await;
    let bob = person(&srv, "bob").await;
    let carol = person(&srv, "carol").await;
    let (bob_id, carol_id) = (bob.client.user_id.clone(), carol.client.user_id.clone());

    // Alice starts an encrypted webinar with Bob as a panelist.
    let general = alice.client.conversation("general").await;
    let r = alice
        .client
        .call_start(
            &general.id,
            &json!({
                "webinar": { "panelists": [bob_id] },
                "e2ee": { "suite": SUITE_NAME, "create": true },
            }),
        )
        .await;
    let started = r.expect(201).json();
    let call = started["call"]["id"].as_str().unwrap().to_owned();
    let group_id = unb64(&started["join"]["e2ee"]["group_id"]);
    let group = CallGroup::create(
        &alice.key,
        alice.identity(),
        &group_id,
        &context(&srv, &call),
    )
    .unwrap();
    alice
        .client
        .wpost(
            &format!("/calls/{call}/e2ee/group"),
            &json!({ "group_id": b64(&group_id) }),
        )
        .await
        .expect(204);
    let media = connect(&started).await;
    let mut alice = Member::new(alice, &call, group, media);

    // Bob joins on the stage, Carol in the audience.
    let (joined, pending) = ask_in(&bob, &call).await;
    assert_eq!(joined["join"]["role"], "panelist");
    alice.admit(&bob_id).await;
    let mut bob = welcomed(&srv, bob, &call, &joined, pending).await;
    let (joined, pending) = ask_in(&carol, &call).await;
    assert_eq!(joined["join"]["role"], "attendee");
    alice.admit(&carol_id).await;
    bob.follow().await;
    let mut carol = welcomed(&srv, carol, &call, &joined, pending).await;

    // Everyone hears the stage, end to end encrypted.
    alice.say(b"welcome").await;
    bob.hears(b"welcome").await;
    carol.hears(b"welcome").await;
    bob.say(b"hello from the panel").await;
    alice.hears(b"hello from the panel").await;
    carol.hears(b"hello from the panel").await;

    // The audience is not heard and does not change the group.
    refused(&srv, &mut alice, &mut bob, &mut carol, b"as attendee").await;
    assert!(!carol.rekey().await, "an attendee's commit is refused");

    // On the stage they re-key, and are heard with the keys of the new epoch.
    give_role(&alice, &mut carol, "panelist").await;
    assert!(carol.rekey().await, "a panelist's commit is taken");
    alice.follow().await;
    bob.follow().await;
    carol.say(b"carol on stage").await;
    alice.hears(b"carol on stage").await;
    bob.hears(b"carol on stage").await;

    // Back in the audience, neither the keys they had nor those of a later epoch help.
    give_role(&alice, &mut carol, "attendee").await;
    refused(
        &srv,
        &mut alice,
        &mut bob,
        &mut carol,
        b"after the demotion",
    )
    .await;
    assert!(!carol.rekey().await, "nor does an attendee commit again");
    assert!(alice.rekey().await);
    bob.follow().await;
    carol.follow().await;
    refused(&srv, &mut alice, &mut bob, &mut carol, b"in a later epoch").await;
}
