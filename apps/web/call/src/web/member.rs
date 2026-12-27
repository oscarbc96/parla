//! The member side of the call module: a signed-in device's call, driven from the browser app.
//!
//! The app (the host) keeps the access token and makes every request to the server; this module
//! never sees one. It runs the member engine (`native_call_member`, through its `port` seam),
//! the frame keys and the media connection (`videocall-client` with the frame crypto hook), and
//! paints remote video into canvases the host positions with [`MemberCall::layout`]. The host's
//! `claimGroup`, `sendKeyPackage`, `sendCommit` and `commitsAfter` take the JSON body (or the
//! epoch) and answer `{ status, body }` (status 0 for no answer); `audience` (a webinar's stage
//! only) answers the same with the attendees' user ids as a JSON array; `rejoin` answers fresh
//! transports (or nothing); `setMedia` says when the module turned the microphone or camera off
//! itself; `onState` gets a JSON state whenever it changes. The host is only ever called from a
//! fresh task, never from inside one of this module's handlers or the library's callbacks, so a
//! host may call back (`leave`, `setMic`) from `onState`. Every decision (request deadlines, the
//! media link and its rejoins, where a Retry goes, what a leave ends) is
//! `native_call_member::driver`, with its tests; this file feeds it events and executes what it
//! says. Timers: one wake-up for the driver (the engine's deadline, a request's, the rejoin's), the
//! frame keys' one deadline, the connection wait and, only while the media is up, the one second
//! tick. All of them end with [`MemberCall::leave`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use call_crypto::{CallContext, DeviceKey};
use js_sys::{Function, Object, Promise, Reflect, Uint8Array};
use native_call_guest::model::{Attempt, Transport, plan};
use native_call_member::driver::{Cmd, Driver, Notify, delay_ms};
use native_call_member::port::{Host, Port, Request};
use native_call_member::wire;
use native_call_member::{Config, Seat};
use protocol::{self as p, MediaTransport};
use serde::{Deserialize, Serialize};
use videocall_client::crypto::FrameCryptoHandle;
use videocall_client::{
    CameraEncoder, MediaDeviceList, MicrophoneEncoderTrait, VideoCallClient,
    VideoCallClientOptions, create_microphone_encoder,
};
use videocall_types::Callback;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, HtmlCanvasElement, HtmlElement, HtmlVideoElement, MediaStream, Window};
use zeroize::Zeroizing;

use super::{CAMERA_KBPS, CONNECT_WAIT_MS, MIC_KBPS, PageCrypto, TICK_MS, init_log, page_clock};
use crate::e2ee::{FrameKeys, SenderState};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfgJson {
    call: String,
    user: String,
    device: String,
    org: String,
    server_url: String,
    /// The group id of the join answer, base64url.
    group_id: String,
    /// The join request said `create`.
    claim: bool,
    #[serde(default)]
    roster: Vec<p::CallRosterEntry>,
    transports: Vec<MediaTransport>,
    /// The identity on the relay, when it is not the user id.
    #[serde(default)]
    relay_user: Option<String>,
    bitrate_kbps: u32,
    /// In a webinar, this person's role. An attendee sends nothing.
    #[serde(default)]
    role: Option<Role>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Role {
    Host,
    Panelist,
    Attendee,
}

impl Role {
    fn seat(self) -> Seat {
        match self {
            Role::Host | Role::Panelist => Seat::Stage,
            Role::Attendee => Seat::Audience,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RejoinJson {
    transports: Vec<MediaTransport>,
    bitrate_kbps: u32,
}

#[derive(Deserialize, Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Placed {
    id: String,
    #[serde(flatten)]
    rect: Rect,
}

struct Media {
    client: VideoCallClient,
    camera: CameraEncoder,
    mic: Box<dyn MicrophoneEncoderTrait>,
}

struct Tile {
    video: HtmlCanvasElement,
    screen: HtmlCanvasElement,
    attached: bool,
}

#[derive(Serialize, PartialEq)]
struct Peer {
    id: String,
    user: String,
    /// `ok`, `waiting` or `cant_decrypt`.
    keys: &'static str,
    video: bool,
}

#[derive(Serialize, PartialEq)]
struct Pair {
    user: String,
    device: String,
}

#[derive(Serialize, PartialEq)]
struct Safety {
    emoji: Vec<String>,
    names: Vec<String>,
    digits: String,
}

/// What the host is told.
#[derive(Serialize, PartialEq)]
struct State {
    /// The engine's phase: `idle`, `claiming`, `joining`, `active`, `failed`, `removed`, `left`.
    e2ee: &'static str,
    epoch: Option<u64>,
    /// `connecting`, `up`, `lost` or `failed`.
    media: &'static str,
    mic: bool,
    camera: bool,
    /// In a webinar's audience: listens, and sends nothing.
    attendee: bool,
    rejoining: bool,
    failure: Option<&'static str>,
    /// When Retry can work again, in ms since 1970 (absolute, not a countdown).
    retry_at_ms: Option<u64>,
    unknown_devices: usize,
    key_changed: Vec<Pair>,
    peers: Vec<Peer>,
    safety: Option<Safety>,
}

struct Member {
    win: Window,
    doc: Document,
    host: JsValue,
    seq: u32,
    call: String,
    relay_user: String,
    root: HtmlElement,
    self_view: HtmlVideoElement,
    /// Every decision; never borrowed across a call into the host, the media or a timer.
    driver: RefCell<Driver>,
    keys: Rc<FrameKeys>,
    slot: Rc<RefCell<Option<Rc<FrameKeys>>>>,
    left: Cell<bool>,
    /// The driver's one timer, and the deadline it is armed for.
    wake: Cell<Option<i32>>,
    wake_at: Cell<Option<Duration>>,
    /// The frame keys' one timer, and the deadline it is armed for (ms on the page clock).
    deadline: Cell<Option<(i32, f64)>>,
    media: RefCell<Option<Media>>,
    media_gen: Cell<u32>,
    attempts: RefCell<Vec<Attempt>>,
    connect_wait: Cell<Option<i32>>,
    bitrate: Cell<u32>,
    tick: Cell<Option<i32>>,
    tick_fn: RefCell<Option<Closure<dyn FnMut()>>>,
    tiles: RefCell<BTreeMap<String, Tile>>,
    rects: RefCell<BTreeMap<String, Rect>>,
    asking_devices: Cell<bool>,
    devices: RefCell<MediaDeviceList>,
    /// A flush of the host's notifications is queued.
    flushing: Cell<bool>,
    /// Wall clock minus page clock at the start, in ms: a monotonic time becomes an absolute one.
    wall_offset_ms: f64,
    last: RefCell<String>,
}

fn now() -> Duration {
    page_clock()
}

fn style(el: &HtmlElement, k: &str, v: &str) {
    let _ = el.style().set_property(k, v);
}

/// Calls `host.<name>(arg)` and waits for what it answers.
async fn ask(host: &JsValue, name: &str, arg: &JsValue) -> Option<JsValue> {
    let f: Function = Reflect::get(host, &JsValue::from_str(name))
        .ok()?
        .dyn_into()
        .ok()?;
    let v = f.call1(host, arg).ok()?;
    JsFuture::from(Promise::resolve(&v)).await.ok()
}

/// A request the host makes: its answer's status (0: none) and body.
async fn http(host: &JsValue, name: &str, arg: &JsValue) -> (u16, Vec<u8>) {
    let Some(r) = ask(host, name, arg).await else {
        return (0, Vec::new());
    };
    let status = Reflect::get(&r, &JsValue::from_str("status"))
        .ok()
        .and_then(|v| v.as_f64())
        .map_or(0, |s| s as u16);
    let body = Reflect::get(&r, &JsValue::from_str("body"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
        .into_bytes();
    (status, body)
}

/// The call of a member device. Exported to the app.
#[wasm_bindgen]
pub struct MemberCall(Rc<Member>);

/// Zeroes what a wrong `deviceKey` holds, when it is bytes of some kind.
fn zero_bytes(v: &JsValue) {
    if let Some(a) = v.dyn_ref::<Uint8Array>() {
        a.fill(0, 0, a.length());
    } else if let Some(b) = v.dyn_ref::<js_sys::ArrayBuffer>() {
        let a = Uint8Array::new(b);
        a.fill(0, 0, a.length());
    } else if js_sys::ArrayBuffer::is_view(v) {
        let view: &js_sys::Object = v.unchecked_ref();
        if let (Ok(buf), Ok(off), Ok(len)) = (
            Reflect::get(view, &JsValue::from_str("buffer")),
            Reflect::get(view, &JsValue::from_str("byteOffset")),
            Reflect::get(view, &JsValue::from_str("byteLength")),
        ) && let (Some(off), Some(len)) = (off.as_f64(), len.as_f64())
        {
            let a = Uint8Array::new_with_byte_offset_and_length(&buf, off as u32, len as u32);
            a.fill(0, 0, a.length());
        }
    }
}

/// Starts a member's call: `cfg` (see [`CfgJson`] and `deviceKey`, 32 bytes, zeroed once
/// copied, and `mount`, the element the call's canvases are put in) and the host's callbacks.
/// The whole `cfg` is checked before the key is touched; errors are fixed texts that never
/// quote a value of `cfg`.
#[wasm_bindgen(js_name = memberStart)]
pub fn member_start(cfg: JsValue, host: JsValue) -> Result<MemberCall, JsValue> {
    console_error_panic_hook::set_once();
    let win = web_sys::window().ok_or("no window")?;
    let doc = win.document().ok_or("no document")?;
    init_log(&win);
    if !cfg.is_object() {
        return Err("cfg is not an object".into());
    }
    // Everything but the key is checked first: a refused cfg leaves the caller's key alone.
    let key_js = Reflect::get(&cfg, &JsValue::from_str("deviceKey"))?;
    let key_arr = key_js.dyn_ref::<Uint8Array>().cloned();
    let Some(key_arr) = key_arr else {
        zero_bytes(&key_js);
        return Err("deviceKey is not bytes".into());
    };
    let mount: HtmlElement = Reflect::get(&cfg, &JsValue::from_str("mount"))?
        .dyn_into()
        .map_err(|_| "mount is not an element")?;
    // A copy without the key and the element, as JSON.
    let plain = Object::assign(&Object::new(), cfg.unchecked_ref());
    let _ = Reflect::delete_property(&plain, &JsValue::from_str("deviceKey"));
    let _ = Reflect::delete_property(&plain, &JsValue::from_str("mount"));
    let json = js_sys::JSON::stringify(&plain)?
        .as_string()
        .unwrap_or_default();
    let c: CfgJson = serde_json::from_str(&json).map_err(|_| "cfg is not valid")?;
    let group_id = wire::unb64(&c.group_id).ok_or("groupId is not base64url")?;
    if key_arr.length() != 32 {
        key_arr.fill(0, 0, key_arr.length());
        return Err("deviceKey must be 32 bytes".into());
    }
    // The key leaves the caller's array here and is held by the engine only.
    let mut seed = Zeroizing::new([0u8; 32]);
    key_arr.copy_to(&mut *seed);
    key_arr.fill(0, 0, 32);
    let device = DeviceKey::from_private_bytes(&seed).map_err(|_| "deviceKey is not a key")?;
    drop(seed);
    let port = Port::new(Config {
        device,
        user_id: c.user.clone(),
        device_id: c.device.clone(),
        context: CallContext {
            org_id: c.org.clone(),
            call_id: c.call.clone(),
            server_url: c.server_url.clone(),
        },
        group_id,
        claim_group: c.claim,
        rekey_every: Some(native_call_member::REKEY_INTERVAL),
        webinar: c.role.map(Role::seat),
    })
    .map_err(|_| "cfg is not accepted")?;

    thread_local! { static SEQ: Cell<u32> = const { Cell::new(0) }; }
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let root: HtmlElement = doc
        .create_element("div")?
        .dyn_into()
        .map_err(|_| "no div")?;
    root.set_class_name("parla-call-media");
    style(&root, "position", "relative");
    style(&root, "width", "100%");
    style(&root, "height", "100%");
    style(&root, "overflow", "hidden");
    mount.append_child(&root)?;
    let self_view: HtmlVideoElement = doc
        .create_element("video")?
        .dyn_into()
        .map_err(|_| "no video")?;
    self_view.set_id(&format!("parla-call-{seq}-self"));
    self_view.set_muted(true);
    let _ = self_view.set_attribute("playsinline", "");
    style(&self_view, "position", "absolute");
    style(&self_view, "display", "none");
    root.append_child(&self_view)?;

    let keys = Rc::new(FrameKeys::new(Box::new(page_clock)));
    let slot = Rc::new(RefCell::new(Some(keys.clone())));
    let wall_offset_ms = js_sys::Date::now() - now().as_secs_f64() * 1000.0;
    let m = Rc::new(Member {
        win,
        doc,
        host,
        seq,
        call: c.call,
        relay_user: c.relay_user.unwrap_or(c.user),
        root,
        self_view,
        driver: RefCell::new(Driver::new(port)),
        keys: keys.clone(),
        slot,
        left: Cell::new(false),
        wake: Cell::new(None),
        wake_at: Cell::new(None),
        deadline: Cell::new(None),
        media: RefCell::new(None),
        media_gen: Cell::new(0),
        attempts: RefCell::new(Vec::new()),
        connect_wait: Cell::new(None),
        bitrate: Cell::new(c.bitrate_kbps),
        tick: Cell::new(None),
        tick_fn: RefCell::new(None),
        tiles: RefCell::new(BTreeMap::new()),
        rects: RefCell::new(BTreeMap::new()),
        asking_devices: Cell::new(false),
        devices: RefCell::new(MediaDeviceList::new()),
        flushing: Cell::new(false),
        wall_offset_ms,
        last: RefCell::new(String::new()),
    });
    let weak = Rc::downgrade(&m);
    keys.set_on_hold(Box::new({
        let w = weak.clone();
        move || {
            if let Some(m) = w.upgrade() {
                spawn_local(async move { m.arm_deadline() });
            }
        }
    }));
    m.devices.borrow_mut().on_loaded = Callback::from(move |_| {
        if let Some(m) = weak.upgrade() {
            spawn_local(async move {
                m.asking_devices.set(false);
                m.apply_mic();
                m.apply_camera();
            });
        }
    });
    // The roster first, then the start (the engine's contract), then the media.
    let first = m
        .driver
        .borrow_mut()
        .start(now(), wire::roster_of(&c.roster));
    m.run(first);
    m.connect(&c.transports);
    Ok(MemberCall(m))
}

#[wasm_bindgen]
impl MemberCall {
    /// The call's roster changed: the `roster` array of the call object, as JSON.
    pub fn roster(&self, json: &str) {
        let Ok(entries) = serde_json::from_str::<Vec<p::CallRosterEntry>>(json) else {
            return;
        };
        self.0.feed(Host::Roster(wire::roster_of(&entries)));
    }

    /// A `call_e2ee_key_package` frame, as the event socket delivered it (JSON).
    #[wasm_bindgen(js_name = keyPackage)]
    pub fn key_package(&self, frame: &str) {
        self.0.frame(frame);
    }

    /// A `call_e2ee_commit` frame.
    pub fn commit(&self, frame: &str) {
        self.0.frame(frame);
    }

    /// A `call_e2ee_welcome` frame.
    pub fn welcome(&self, frame: &str) {
        self.0.frame(frame);
    }

    /// A `call_e2ee_group` frame: the call's orphaned group was replaced by a new one.
    #[wasm_bindgen(js_name = groupReset)]
    pub fn group_reset(&self, frame: &str) {
        self.0.frame(frame);
    }

    /// The event socket came back: frames may have been missed.
    pub fn resync(&self) {
        self.0.feed(Host::Resync);
    }

    /// The attendee list or its counts changed (`call_audience`).
    #[wasm_bindgen(js_name = audienceChanged)]
    pub fn audience_changed(&self) {
        self.0.feed(Host::AudienceChanged);
    }

    /// The server gave this person another role: `host`, `panelist` or `attendee`. The
    /// microphone and camera are off after it, whichever way it went.
    #[wasm_bindgen(js_name = setRole)]
    pub fn set_role(&self, role: &str) {
        let seat = match role {
            "host" | "panelist" => Seat::Stage,
            "attendee" => Seat::Audience,
            _ => return,
        };
        if self.0.left.get() {
            return;
        }
        let cmds = self.0.driver.borrow_mut().set_seat(now(), seat);
        self.0.run(cmds);
    }

    #[wasm_bindgen(js_name = setMic)]
    pub fn set_mic(&self, on: bool) {
        if self.0.driver.borrow_mut().set_mic(on) {
            self.0.apply_mic();
        }
        // A refused one still has the host to tell.
        self.0.settle();
    }

    #[wasm_bindgen(js_name = setCamera)]
    pub fn set_camera(&self, on: bool) {
        if self.0.driver.borrow_mut().set_camera(on) {
            self.0.apply_camera();
        }
        self.0.settle();
    }

    /// Where the video goes: a JSON array of `{ id, x, y, width, height }` in CSS pixels
    /// inside the mount, `id` `self` or a peer's id from the state. Not listed: hidden.
    pub fn layout(&self, rects: &str) {
        if self.0.left.get() {
            return;
        }
        let Ok(list) = serde_json::from_str::<Vec<Placed>>(rects) else {
            return;
        };
        *self.0.rects.borrow_mut() = list.into_iter().map(|p| (p.id, p.rect)).collect();
        self.0.place_all();
    }

    /// A person's Retry: the media again if its link failed, the group again if the engine
    /// failed. A call that is fine has nothing to retry.
    pub fn retry(&self) {
        if self.0.left.get() {
            return;
        }
        let cmds = self.0.driver.borrow_mut().retry(now());
        self.0.run(cmds);
    }

    /// Leaves: every timer, the media, the canvases and the keys end here.
    pub fn leave(&self) {
        self.0.leave();
    }
}

impl Member {
    // ------------------------------------------------------------ engine

    fn feed(self: &Rc<Self>, h: Host<'_>) {
        if self.left.get() {
            return;
        }
        let cmds = self.driver.borrow_mut().host(now(), h);
        self.run(cmds);
    }

    fn frame(self: &Rc<Self>, text: &str) {
        let Ok(f) = serde_json::from_str::<p::Ephemeral>(text) else {
            return;
        };
        let Some((call, input)) = wire::input_of(&f) else {
            return;
        };
        if self.left.get() || call != self.call {
            return;
        }
        let cmds = self.driver.borrow_mut().input(now(), input);
        self.run(cmds);
    }

    /// Executes what the driver says, in order, with no borrow of it held, then re-arms the
    /// timers and queues the host's notifications.
    fn run(self: &Rc<Self>, cmds: Vec<Cmd>) {
        for c in cmds {
            match c {
                Cmd::Ask { id, req } => self.request(id, req),
                Cmd::ResetKeys => self.keys.reset(),
                Cmd::NewGroup => self.keys.restart(),
                Cmd::InstallKeys(k) => {
                    let ok = match self.keys.install(*k) {
                        Ok(packets) => {
                            // The client is cloned out: a library callback from
                            // `deliver_media` may reach `disconnect_media`, which takes the
                            // media mutably.
                            let client = self.media.borrow().as_ref().map(|m| m.client.clone());
                            if let Some(client) = client {
                                for p in packets {
                                    client.deliver_media(p);
                                }
                            }
                            true
                        }
                        Err(e) => {
                            log::warn!("keys not installed: {e}");
                            false
                        }
                    };
                    self.driver.borrow_mut().keys_installed(ok);
                }
                Cmd::TryTransport(i) => self.try_transport(i),
                Cmd::MediaUp => {
                    self.start_tick();
                    self.apply_mic();
                    self.apply_camera();
                }
                Cmd::DropMedia => self.disconnect_media(),
                Cmd::AskRejoin { id } => self.ask_rejoin(id),
                Cmd::StopSending => self.keys.stop_sending(),
                // The driver already turned both off: a new role never starts a device.
                Cmd::Seat(_) => {
                    self.apply_mic();
                    self.apply_camera();
                }
            }
        }
        self.settle();
    }

    /// After every handler: the driver's one timer, the keys' deadline, and the flush of what
    /// the host is to be told (a task of its own, so the host is never called from in here).
    fn settle(self: &Rc<Self>) {
        self.arm_wake();
        self.arm_deadline();
        if self.driver.borrow().has_notifications() && !self.flushing.replace(true) {
            let w = Rc::downgrade(self);
            spawn_local(async move {
                if let Some(m) = w.upgrade() {
                    m.flush();
                }
            });
        }
    }

    /// Tells the host what changed. No borrow of the driver or the media is held while the
    /// host runs, so it may call back into the module.
    fn flush(self: &Rc<Self>) {
        self.flushing.set(false);
        let queue = self.driver.borrow_mut().take_notifications();
        for n in queue {
            match n {
                Notify::State => self.emit(),
                Notify::Media => self.tell_media(),
            }
        }
        // The host may have changed something in a callback.
        self.settle();
    }

    /// Makes the host's request `id` and gives the driver its answer. The driver gives up on
    /// its own after its deadline, so a host that never answers is not waited for.
    fn request(self: &Rc<Self>, id: u64, r: Request) {
        let w = Rc::downgrade(self);
        let host = self.host.clone();
        spawn_local(async move {
            let (name, arg) = match &r {
                Request::ClaimGroup { group_id, replaces } => (
                    "claimGroup",
                    json_arg(&wire::group_body(group_id, replaces.as_deref())),
                ),
                Request::SendKeyPackage(kp) => {
                    ("sendKeyPackage", json_arg(&wire::key_package_body(kp)))
                }
                Request::PostCommit(c) => ("sendCommit", json_arg(&wire::commit_body(c))),
                Request::FetchCommits { after } => {
                    ("commitsAfter", JsValue::from_f64(*after as f64))
                }
                Request::FetchAudience => ("audience", JsValue::NULL),
            };
            let (status, body) = http(&host, name, &arg).await;
            if let Some(m) = w.upgrade() {
                m.answer(id, status, &body);
            }
        });
    }

    fn answer(self: &Rc<Self>, id: u64, status: u16, body: &[u8]) {
        if self.left.get() {
            return;
        }
        let cmds = self.driver.borrow_mut().answer(now(), id, status, body);
        self.run(cmds);
    }

    /// The driver's one timer, replaced or cancelled.
    fn arm_wake(self: &Rc<Self>) {
        let at = self.driver.borrow().next_wake();
        if self.left.get() || at.is_none() {
            if let Some(id) = self.wake.take() {
                self.win.clear_timeout_with_handle(id);
            }
            self.wake_at.set(None);
            return;
        }
        if self.wake.get().is_some() && self.wake_at.get() == at {
            return;
        }
        if let Some(id) = self.wake.take() {
            self.win.clear_timeout_with_handle(id);
        }
        let Some(at) = at else { return };
        let m = self.clone();
        let c = Closure::once_into_js(move || {
            m.wake.set(None);
            m.wake_at.set(None);
            if !m.left.get() {
                let cmds = m.driver.borrow_mut().on_wake(now());
                m.run(cmds);
            }
        });
        if let Ok(id) = self
            .win
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                c.unchecked_ref(),
                delay_ms(now(), at),
            )
        {
            self.wake.set(Some(id));
            self.wake_at.set(Some(at));
        }
    }

    /// One timer for the frame keys' next deadline (a held frame or the previous epoch's keys
    /// running out), unless one is armed for no later.
    fn arm_deadline(self: &Rc<Self>) {
        if self.left.get() {
            return;
        }
        let Some(at) = self.keys.next_deadline() else {
            return;
        };
        let at_ms = at.as_secs_f64() * 1000.0;
        if let Some((id, armed)) = self.deadline.get() {
            if armed <= at_ms {
                return;
            }
            self.win.clear_timeout_with_handle(id);
            self.deadline.set(None);
        }
        let delay = delay_ms(now(), at);
        let m = self.clone();
        let c = Closure::once_into_js(move || {
            m.deadline.set(None);
            m.keys.expire();
            m.arm_deadline();
        });
        if let Ok(id) = self
            .win
            .set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), delay)
        {
            self.deadline.set(Some((id, at_ms)));
        }
    }

    // ------------------------------------------------------------- state

    fn state(&self) -> State {
        let driver = self.driver.borrow();
        let view = driver.view();
        let tiles = self.tiles.borrow();
        let media = self.media.borrow();
        let peers = tiles
            .keys()
            .map(|sid| {
                let client = media.as_ref().map(|m| &m.client);
                let user = client
                    .and_then(|c| c.get_peer_user_id(sid))
                    .unwrap_or_default();
                let keys = match self.keys.sender_state(user.as_bytes()) {
                    SenderState::Ok => "ok",
                    SenderState::WaitingForKeys => "waiting",
                    SenderState::CantDecrypt => "cant_decrypt",
                };
                Peer {
                    id: sid.clone(),
                    video: client.is_some_and(|c| c.is_video_enabled_for_peer(sid)),
                    user,
                    keys,
                }
            })
            .collect();
        State {
            e2ee: view.e2ee,
            epoch: view.epoch,
            media: view.link.name(),
            mic: view.mic,
            camera: view.camera,
            attendee: view.attendee,
            rejoining: view.rejoining,
            failure: view.failure,
            retry_at_ms: view
                .retry_at
                .map(|t| (self.wall_offset_ms + t.as_secs_f64() * 1000.0).max(0.0) as u64),
            unknown_devices: view.unknown_devices,
            key_changed: view
                .key_changed
                .into_iter()
                .map(|(user, device)| Pair { user, device })
                .collect(),
            peers,
            safety: driver.safety_code().map(|c| Safety {
                emoji: c.emoji.iter().map(|e| e.symbol.to_owned()).collect(),
                names: c.emoji.iter().map(|e| e.name.to_owned()).collect(),
                digits: c.digits,
            }),
        }
    }

    /// Tells the host, when the state is not the one it has. Only [`Member::flush`] calls it.
    fn emit(&self) {
        let Ok(json) = serde_json::to_string(&self.state()) else {
            return;
        };
        if *self.last.borrow() == json {
            return;
        }
        *self.last.borrow_mut() = json.clone();
        if let Ok(f) = Reflect::get(&self.host, &JsValue::from_str("onState"))
            .and_then(|f| f.dyn_into::<Function>())
        {
            let _ = f.call1(&self.host, &JsValue::from_str(&json));
        }
    }

    // ------------------------------------------------------------- media

    /// Starts the media over a plan of the transports.
    fn connect(self: &Rc<Self>, transports: &[MediaTransport]) {
        let wt =
            js_sys::Reflect::has(&self.win, &JsValue::from_str("WebTransport")).unwrap_or(false);
        let plan = plan(transports, wt);
        let n = plan.len();
        *self.attempts.borrow_mut() = plan;
        let cmds = self.driver.borrow_mut().start_media(now(), n);
        self.run(cmds);
    }

    /// Connects over the plan's `i`th transport.
    fn try_transport(self: &Rc<Self>, i: usize) {
        self.disconnect_media();
        let attempt = self.attempts.borrow().get(i).cloned();
        let Some(attempt) = attempt else {
            self.lost();
            return;
        };
        let generation = self.media_gen.get() + 1;
        self.media_gen.set(generation);
        let weak = Rc::downgrade(self);
        let live = move || {
            weak.upgrade()
                .filter(|m| m.media_gen.get() == generation && !m.left.get())
        };
        let (ws, wt) = match attempt.kind {
            Transport::WebSocket => (vec![attempt.url.clone()], vec![]),
            Transport::WebTransport => (vec![], vec![attempt.url.clone()]),
        };
        let seq = self.seq;
        let on_connected = {
            let live = live.clone();
            Callback::from(move |_| {
                if let Some(m) = live() {
                    m.connected();
                }
            })
        };
        let on_lost = {
            let live = live.clone();
            Callback::from(move |_: JsValue| {
                if let Some(m) = live() {
                    m.lost();
                }
            })
        };
        let on_added = {
            let live = live.clone();
            Callback::from(move |sid: String| {
                if let Some(m) = live() {
                    m.add_tile(&sid);
                }
            })
        };
        let on_removed = {
            let live = live.clone();
            Callback::from(move |sid: String| {
                if let Some(m) = live() {
                    m.remove_tile(&sid);
                }
            })
        };
        // Frame encryption is on for every member call, with no clear fallback: until keys
        // arrive nothing is sent and frames are held, then dropped.
        let opts = VideoCallClientOptions {
            frame_crypto: Some(FrameCryptoHandle::new(
                Rc::new(PageCrypto(self.slot.clone()))
                    as Rc<dyn videocall_client::crypto::FrameCrypto>,
            )),
            enable_webtransport: attempt.kind == Transport::WebTransport,
            on_peer_added: on_added,
            on_peer_first_frame: Callback::noop(),
            on_peer_removed: Some(on_removed),
            get_peer_video_canvas_id: Callback::from(move |sid: String| {
                format!("parla-call-{seq}-v-{sid}")
            }),
            get_peer_screen_canvas_id: Callback::from(move |sid: String| {
                format!("parla-call-{seq}-s-{sid}")
            }),
            user_id: self.relay_user.clone(),
            meeting_id: self.call.clone(),
            websocket_urls: ws,
            webtransport_urls: wt,
            on_connected,
            on_connection_lost: on_lost,
            enable_diagnostics: false,
            diagnostics_update_interval_ms: None,
            enable_health_reporting: false,
            health_reporting_interval_ms: None,
            on_encoder_settings_update: None,
            rtt_testing_period_ms: 1_000,
            rtt_probe_interval_ms: Some(200),
            on_meeting_info: None,
            on_meeting_ended: None,
            on_speaking_changed: None,
            on_audio_level_changed: None,
            vad_threshold: None,
            on_meeting_activated: None,
            on_participant_admitted: None,
            on_participant_rejected: None,
            on_waiting_room_updated: None,
            on_peer_left: None,
            on_peer_joined: None,
        };
        let mut client = VideoCallClient::new(opts);
        let kbps = self
            .bitrate
            .get()
            .saturating_sub(MIC_KBPS)
            .clamp(100, CAMERA_KBPS);
        let mut camera =
            CameraEncoder::new(client.clone(), &self.self_view.id(), kbps, Callback::noop());
        camera.set_force_keyframe_flag(client.force_camera_keyframe_flag());
        let mic = create_microphone_encoder(
            client.clone(),
            MIC_KBPS,
            Callback::noop(),
            Callback::noop(),
            None,
        );
        let failed = client.connect().is_err();
        *self.media.borrow_mut() = Some(Media {
            client,
            camera,
            mic,
        });
        if failed {
            self.lost();
            return;
        }
        // A transport that never answers counts as lost.
        let weak = Rc::downgrade(self);
        let timeout = Closure::once_into_js(move || {
            if let Some(m) = weak.upgrade() {
                m.connect_wait.set(None);
                if m.media_gen.get() == generation && !m.left.get() {
                    m.lost();
                }
            }
        });
        if let Ok(id) = self
            .win
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                timeout.unchecked_ref(),
                CONNECT_WAIT_MS,
            )
        {
            self.connect_wait.set(Some(id));
        }
    }

    /// The library said the media connected.
    fn connected(self: &Rc<Self>) {
        if let Some(id) = self.connect_wait.take() {
            self.win.clear_timeout_with_handle(id);
        }
        let cmds = self.driver.borrow_mut().connected(now());
        self.run(cmds);
    }

    /// The media dropped, or a transport did not connect: the driver says what next.
    fn lost(self: &Rc<Self>) {
        if self.left.get() {
            return;
        }
        let cmds = self.driver.borrow_mut().lost(now());
        self.run(cmds);
    }

    /// Asks the host for new transports (the tickets are single use). The driver ends the
    /// wait itself after its deadline.
    fn ask_rejoin(self: &Rc<Self>, id: u64) {
        let w = Rc::downgrade(self);
        let host = self.host.clone();
        spawn_local(async move {
            let got = ask(&host, "rejoin", &JsValue::NULL).await;
            let parsed = got
                .filter(|v| !v.is_null() && !v.is_undefined())
                .and_then(|v| js_sys::JSON::stringify(&v).ok())
                .and_then(|s| s.as_string())
                .and_then(|s| serde_json::from_str::<RejoinJson>(&s).ok());
            let Some(m) = w.upgrade() else { return };
            if m.left.get() {
                return;
            }
            match parsed {
                Some(j) => {
                    // The driver ignores an answer it stopped waiting for; the plan and
                    // bitrate are only taken when it will use them.
                    let wt = js_sys::Reflect::has(&m.win, &JsValue::from_str("WebTransport"))
                        .unwrap_or(false);
                    let plan = plan(&j.transports, wt);
                    let n = plan.len();
                    let cmds = m.driver.borrow_mut().rejoin_answer(now(), id, Some(n));
                    if !cmds.is_empty() {
                        m.bitrate.set(j.bitrate_kbps);
                        *m.attempts.borrow_mut() = plan;
                    }
                    m.run(cmds);
                }
                None => {
                    let cmds = m.driver.borrow_mut().rejoin_answer(now(), id, None);
                    m.run(cmds);
                }
            }
        });
    }

    fn disconnect_media(&self) {
        self.media_gen.set(self.media_gen.get() + 1);
        if let Some(id) = self.connect_wait.take() {
            self.win.clear_timeout_with_handle(id);
        }
        self.stop_tick();
        if let Some(mut m) = self.media.borrow_mut().take() {
            m.camera.set_enabled(false);
            m.camera.stop();
            m.mic.set_enabled(false);
            m.mic.stop();
            let _ = m.client.disconnect();
        }
        for (_, tile) in std::mem::take(&mut *self.tiles.borrow_mut()) {
            tile.video.remove();
            tile.screen.remove();
        }
        style(&self.self_view, "display", "none");
        self.driver.borrow_mut().changed();
    }

    /// The one second tick, only while the media is up: tiles, the keys' state and the
    /// microphone and camera flags a heartbeat carries.
    fn start_tick(self: &Rc<Self>) {
        if self.tick.get().is_some() {
            return;
        }
        let weak: Weak<Member> = Rc::downgrade(self);
        let c = Closure::<dyn FnMut()>::new(move || {
            if let Some(m) = weak.upgrade() {
                m.refresh();
            }
        });
        if let Ok(id) = self
            .win
            .set_interval_with_callback_and_timeout_and_arguments_0(
                c.as_ref().unchecked_ref(),
                TICK_MS,
            )
        {
            self.tick.set(Some(id));
            *self.tick_fn.borrow_mut() = Some(c);
        }
    }

    fn stop_tick(&self) {
        if let Some(id) = self.tick.take() {
            self.win.clear_interval_with_handle(id);
        }
        self.tick_fn.borrow_mut().take();
    }

    // ------------------------------------------------------------- tiles

    fn add_tile(self: &Rc<Self>, sid: &str) {
        if self.tiles.borrow().contains_key(sid) {
            return;
        }
        let make = |id: String| -> Option<HtmlCanvasElement> {
            let c: HtmlCanvasElement = self.doc.create_element("canvas").ok()?.dyn_into().ok()?;
            c.set_id(&id);
            style(&c, "position", "absolute");
            style(&c, "display", "none");
            self.root.append_child(&c).ok()?;
            Some(c)
        };
        let seq = self.seq;
        let (Some(video), Some(screen)) = (
            make(format!("parla-call-{seq}-v-{sid}")),
            make(format!("parla-call-{seq}-s-{sid}")),
        ) else {
            return;
        };
        self.tiles.borrow_mut().insert(
            sid.to_owned(),
            Tile {
                video,
                screen,
                attached: false,
            },
        );
        // The library is inside its own packet handler now; the canvases go to it once that
        // has returned.
        let m = self.clone();
        spawn_local(async move { m.refresh() });
    }

    fn remove_tile(self: &Rc<Self>, sid: &str) {
        if let Some(t) = self.tiles.borrow_mut().remove(sid) {
            t.video.remove();
            t.screen.remove();
        }
        self.driver.borrow_mut().changed();
        self.settle();
    }

    fn refresh(self: &Rc<Self>) {
        if self.left.get() {
            return;
        }
        {
            let media = self.media.borrow();
            let Some(m) = media.as_ref() else { return };
            for (sid, tile) in self.tiles.borrow_mut().iter_mut() {
                if !tile.attached {
                    tile.attached = m
                        .client
                        .set_peer_video_canvas(sid, tile.video.clone())
                        .is_ok()
                        && m.client
                            .set_peer_screen_canvas(sid, tile.screen.clone())
                            .is_ok();
                }
            }
            // Re-affirmed so a heartbeat after a reconnect inside the library carries them.
            let (mic, camera) = self.wanted();
            m.client.set_audio_enabled(mic);
            m.client.set_video_enabled(camera);
        }
        self.place_all();
        self.driver.borrow_mut().changed();
        self.settle();
    }

    fn place_all(&self) {
        let rects = self.rects.borrow();
        let place = |el: &HtmlElement, rect: Option<&Rect>, shown: bool| match rect {
            Some(r) if shown => {
                style(el, "display", "block");
                style(el, "left", &format!("{}px", r.x));
                style(el, "top", &format!("{}px", r.y));
                style(el, "width", &format!("{}px", r.width));
                style(el, "height", &format!("{}px", r.height));
            }
            _ => style(el, "display", "none"),
        };
        place(&self.self_view, rects.get("self"), self.wanted().1);
        let media = self.media.borrow();
        for (sid, tile) in self.tiles.borrow().iter() {
            let on = media
                .as_ref()
                .is_some_and(|m| m.client.is_video_enabled_for_peer(sid));
            place(&tile.video, rects.get(sid), on);
        }
    }

    // ------------------------------------------------- microphone, camera

    /// The microphone and camera the person asked for.
    fn wanted(&self) -> (bool, bool) {
        let v = self.driver.borrow().view();
        (v.mic, v.camera)
    }

    fn apply_mic(self: &Rc<Self>) {
        let on = self.wanted().0;
        let id = self.devices.borrow().audio_inputs.selected();
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        if on {
            if id.is_empty() {
                drop(media);
                return self.need_devices();
            }
            m.mic.select(id);
            m.mic.set_enabled(true);
            m.mic.start();
        } else {
            m.mic.set_enabled(false);
            m.mic.stop();
        }
        m.client.set_audio_enabled(on);
    }

    fn apply_camera(self: &Rc<Self>) {
        let on = self.wanted().1;
        let id = self.devices.borrow().video_inputs.selected();
        let mut media = self.media.borrow_mut();
        let Some(m) = media.as_mut() else { return };
        if on {
            if id.is_empty() {
                drop(media);
                return self.need_devices();
            }
            m.camera.select(id);
            m.camera.set_enabled(true);
            m.camera.start();
        } else {
            m.camera.set_enabled(false);
            m.camera.stop();
        }
        m.client.set_video_enabled(on);
        drop(media);
        self.place_all();
    }

    /// Device ids stay empty until the page may use the devices: ask, then list them. A refusal
    /// turns the microphone and camera back off and tells the host.
    fn need_devices(self: &Rc<Self>) {
        if self.asking_devices.replace(true) {
            return;
        }
        let m = self.clone();
        spawn_local(async move {
            let (mic, camera) = m.wanted();
            if grant(&m.win, mic, camera).await.is_err() {
                m.asking_devices.set(false);
                m.driver.borrow_mut().media_refused();
                m.settle();
                return;
            }
            m.devices.borrow_mut().load();
        });
    }

    fn tell_media(&self) {
        let (mic, camera) = self.wanted();
        let o = Object::new();
        let _ = Reflect::set(&o, &"mic".into(), &mic.into());
        let _ = Reflect::set(&o, &"camera".into(), &camera.into());
        if let Ok(f) = Reflect::get(&self.host, &JsValue::from_str("setMedia"))
            .and_then(|f| f.dyn_into::<Function>())
        {
            let _ = f.call1(&self.host, &o);
        }
    }

    // ------------------------------------------------------------- leave

    fn leave(self: &Rc<Self>) {
        if self.left.replace(true) {
            return;
        }
        // The engine drops the keys (a clear) and ends; no request is made any more.
        let cmds = self.driver.borrow_mut().leave(now());
        for c in cmds {
            if let Cmd::ResetKeys = c {
                self.keys.reset();
            }
        }
        if let Some(id) = self.wake.take() {
            self.win.clear_timeout_with_handle(id);
        }
        self.wake_at.set(None);
        if let Some((id, _)) = self.deadline.take() {
            self.win.clear_timeout_with_handle(id);
        }
        self.disconnect_media();
        self.keys.clear();
        self.slot.borrow_mut().take();
        self.root.remove();
        // The last state ("left") still goes to the host, from a task of its own.
        self.settle();
    }
}

fn json_arg<T: Serialize>(v: &T) -> JsValue {
    JsValue::from_str(&serde_json::to_string(v).unwrap_or_default())
}

/// Asks for the microphone and or camera and lets go of them at once.
async fn grant(win: &Window, audio: bool, video: bool) -> Result<(), JsValue> {
    let devices = win.navigator().media_devices()?;
    let c = web_sys::MediaStreamConstraints::new();
    c.set_audio(&JsValue::from_bool(audio));
    c.set_video(&JsValue::from_bool(video));
    let stream: MediaStream = JsFuture::from(devices.get_user_media_with_constraints(&c)?)
        .await?
        .dyn_into()?;
    for t in stream.get_tracks().iter() {
        if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
            t.stop();
        }
    }
    Ok(())
}
