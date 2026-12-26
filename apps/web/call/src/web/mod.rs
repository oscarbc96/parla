//! The browser part: reads the page, checks the browser, talks to this
//! server (entry route and guest socket) and drives `videocall-client` for
//! the media. Every decision is [`Model::update`]'s; this module only carries
//! out its effects and draws the result. No text is written here: it all
//! comes from [`crate::strings`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use js_sys::{Function, Reflect};
use protocol::{CallGuestFrame, CallGuestHello};
use videocall_client::crypto::FrameCryptoHandle;
use videocall_client::{
    CameraEncoder, MediaDeviceList, MicrophoneEncoderTrait, VideoCallClient,
    VideoCallClientOptions, create_microphone_encoder,
};
use videocall_diagnostics::{Metric, MetricValue};
use videocall_types::Callback;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AnalyserNode, AudioContext, CloseEvent, Document, Element, HtmlButtonElement,
    HtmlCanvasElement, HtmlElement, HtmlInputElement, HtmlTextAreaElement, HtmlVideoElement,
    MediaStream, MediaStreamConstraints, MessageEvent, RequestCredentials, RequestInit,
    RequestMode, Response, WebSocket, Window, Worker,
};

use crate::e2ee::{FrameKeys, SenderState};
mod member; // member hook
use crate::group::{Action, GuestE2ee, KEYS_WAIT};
use crate::model::{
    Effect, EndAction, Event, Mic, Model, Outcome, PeerReports, Phase, Place, Protection,
    Transport, parse_events, parse_place, refusal, tile_state,
};
use crate::strings::Text;
use crate::support::{Support, verdict};
use crate::webinar::{Notice, QuestionState, REACTIONS, sorted};

/// Camera bitrate the encoder starts at; the relay's per-sender cap is
/// higher and its rate control steps down from here.
const CAMERA_KBPS: u32 = 1_000;
const MIC_KBPS: u32 = 50;
/// A transport that has not connected by then counts as failed.
const CONNECT_WAIT_MS: i32 = 10_000;
/// How often the call view refreshes the tiles and re-affirms the
/// microphone and camera flags, as upstream's own page does; only while
/// the media is up.
const TICK_MS: i32 = 1_000;
const SELF_VIEW: &str = "self-view";
/// How long summed reactions stay on screen (the CSS animation's length).
const REACTIONS_MS: i32 = 4_000;

/// The page's elements and the strings put in them at start.
const TEXTS: &[(&str, Text)] = &[
    ("t-heading", Text::Heading),
    ("t-name", Text::NameLabel),
    ("t-name-hint", Text::NameHint),
    ("check", Text::CheckDevices),
    ("t-waiting", Text::Waiting),
    ("t-people", Text::People),
    ("t-people-call", Text::People),
    ("wait-leave", Text::Leave),
    ("t-waiting-hint", Text::WaitingHint),
    ("t-step-admit", Text::StepAdmit),
    ("t-step-devices", Text::StepDevices),
    ("copy-link", Text::CopyLink),
    ("t-unsupported", Text::Unsupported),
    ("t-use-another", Text::UseAnotherBrowser),
    ("t-self", Text::You),
    ("t-verify-intro", Text::VerifyIntro),
    ("t-safety", Text::SafetyCode),
    ("t-codes-differ", Text::CodesDiffer),
    ("t-fingerprint", Text::Fingerprint),
    ("t-fingerprint-hint", Text::FingerprintHint),
    ("t-reactions", Text::Reactions),
    ("t-questions", Text::Questions),
    ("t-ask", Text::AskLabel),
    ("t-ask-anon", Text::AskAnonymously),
    ("ask", Text::Ask),
    ("no-questions", Text::NoQuestions),
    ("notice-unmute", Text::Unmute),
    ("notice-camera", Text::TurnOnCamera),
    ("notice-close", Text::Close),
];

/// One media connection with its encoders; rebuilt for every attempt.
struct Media {
    client: VideoCallClient,
    camera: CameraEncoder,
    mic: Box<dyn MicrophoneEncoderTrait>,
}

/// A remote participant's tile.
struct Tile {
    el: Element,
    /// Whether the library took its canvases. `on_peer_added` fires while
    /// the library holds its own state, so they are handed over later.
    attached: bool,
    /// What the library has published about the peer's media.
    reports: PeerReports,
}

struct Socket {
    ws: WebSocket,
    _open: Closure<dyn FnMut(web_sys::Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _close: Closure<dyn FnMut(CloseEvent)>,
}

struct Preview {
    stream: MediaStream,
    context: Option<AudioContext>,
}

struct App {
    doc: Document,
    win: Window,
    origin: String,
    place: Place,
    model: RefCell<Model>,
    socket: RefCell<Option<Socket>>,
    socket_gen: Cell<u32>,
    media: RefCell<Option<Media>>,
    media_gen: Cell<u32>,
    /// The call's frame keys, when the call is encrypted. They outlive each
    /// media attempt: a reconnect keeps the send counters, so no nonce is
    /// ever used twice under a key (D 4.5). Cleared when the call ends. The
    /// media client reaches them through [`PageCrypto`].
    keys: Rc<RefCell<Option<Rc<FrameKeys>>>>,
    /// The guest's MLS session (D 6.3), when the call is encrypted.
    e2ee: RefCell<Option<GuestE2ee>>,
    /// The one timer armed for the frame keys' next deadline, and when.
    deadline: Cell<Option<(i32, f64)>>,
    /// The timer of [`Event::KeysTimeout`].
    keys_wait: Cell<Option<i32>>,
    /// Whether the safety code panel is open.
    verify_open: Cell<bool>,
    devices: RefCell<MediaDeviceList>,
    preview: RefCell<Option<Preview>>,
    /// Bumped on every preview request; a slower, older request lets go of
    /// what it got.
    preview_gen: Cell<u32>,
    /// Remote tiles by session id.
    tiles: RefCell<BTreeMap<String, Tile>>,
    tick: Cell<Option<i32>>,
    /// The microphone, the camera, waits for the device list (no id yet).
    mic_pending: Cell<bool>,
    cam_pending: Cell<bool>,
    /// The timer that hides the summed reactions.
    reactions_timer: Cell<Option<i32>>,
    keep: RefCell<Vec<Closure<dyn FnMut()>>>,
}

/// The library logs through `log`; this sends it to the console: warnings
/// and errors, or everything from debug up with `?debug` in the address.
struct ConsoleLog;

impl log::Log for ConsoleLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::max_level()
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = JsValue::from_str(&format!("[{}] {}", r.target(), r.args()));
        match r.level() {
            log::Level::Error => web_sys::console::error_1(&line),
            log::Level::Warn => web_sys::console::warn_1(&line),
            _ => web_sys::console::log_1(&line),
        }
    }
    fn flush(&self) {}
}

static LOGGER: ConsoleLog = ConsoleLog;

fn init_log(win: &Window) {
    let debug = win
        .location()
        .search()
        .is_ok_and(|s| s.split(['?', '&']).any(|p| p == "debug"));
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(if debug {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Warn
        });
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    let Some(win) = web_sys::window() else { return };
    let Some(doc) = win.document() else { return };
    // member hook: only the guest page runs the guest flow
    if doc.get_element_by_id("s-done").is_none() {
        return;
    }
    init_log(&win);
    choose_locale(&win, &doc);
    fill_texts(&doc);
    spawn_local(async move {
        let support = detect(&win, &doc).await;
        if let Err(missing) = verdict(&support) {
            show_unsupported(&doc, &missing);
            wire_copy(&win, &doc);
            return;
        }
        let loc = win.location();
        let origin = loc.origin().unwrap_or_default();
        let Some(place) = parse_place(&loc.pathname().unwrap_or_default()) else {
            show_only(&doc, "s-done");
            show_end(&doc, Outcome::LinkInvalid);
            return;
        };
        let app = Rc::new(App {
            doc,
            win,
            origin,
            place,
            model: RefCell::new(Model::new(support.webtransport)),
            socket: RefCell::new(None),
            socket_gen: Cell::new(0),
            media: RefCell::new(None),
            media_gen: Cell::new(0),
            devices: RefCell::new(MediaDeviceList::new()),
            preview: RefCell::new(None),
            preview_gen: Cell::new(0),
            tiles: RefCell::new(BTreeMap::new()),
            tick: Cell::new(None),
            mic_pending: Cell::new(false),
            cam_pending: Cell::new(false),
            reactions_timer: Cell::new(None),
            keep: RefCell::new(vec![]),
            keys: Rc::new(RefCell::new(None)),
            e2ee: RefCell::new(None),
            deadline: Cell::new(None),
            keys_wait: Cell::new(None),
            verify_open: Cell::new(false),
        });
        // Once the device list is there, a microphone or camera that waited
        // for it starts.
        let a = app.clone();
        app.devices.borrow_mut().on_loaded = Callback::from(move |_| {
            let a = a.clone();
            spawn_local(async move {
                if a.model.borrow().phase != Phase::InCall {
                    return;
                }
                let (mic, cam) = {
                    let m = a.model.borrow();
                    (m.mic, m.camera)
                };
                if a.mic_pending.replace(false) && mic {
                    set_mic(&a, true);
                }
                if a.cam_pending.replace(false) && cam {
                    set_camera(&a, true);
                }
            });
        });
        wire(&app);
        render(&app);
    });
}

// ---------------------------------------------------------------- support

fn has(target: &JsValue, name: &str) -> bool {
    Reflect::get(target, &JsValue::from_str(name))
        .map(|v| !v.is_undefined() && !v.is_null())
        .unwrap_or(false)
}

/// Whether `window[name]` is the browser's own (not the polyfill).
fn native(win: &Window, name: &str) -> bool {
    let Ok(v) = Reflect::get(win, &JsValue::from_str(name)) else {
        return false;
    };
    let Some(f) = v.dyn_ref::<Function>() else {
        return false;
    };
    f.to_string()
        .as_string()
        .is_some_and(|s| s.contains("[native code]"))
}

async fn detect(win: &Window, doc: &Document) -> Support {
    let nav: JsValue = win.navigator().into();
    let media_devices = Reflect::get(&nav, &JsValue::from_str("mediaDevices")).unwrap_or_default();
    let track_processor_window = native(win, "MediaStreamTrackProcessor");
    let track_processor_worker = if track_processor_window {
        true
    } else {
        probe_worker(win, doc).await
    };
    Support {
        webassembly: has(win, "WebAssembly"),
        websocket: has(win, "WebSocket"),
        get_user_media: !media_devices.is_undefined() && has(&media_devices, "getUserMedia"),
        video_encoder: has(win, "VideoEncoder"),
        video_decoder: has(win, "VideoDecoder"),
        audio_worklet: has(win, "AudioWorkletNode"),
        track_processor_window,
        track_processor_worker,
        webtransport: has(win, "WebTransport"),
    }
}

/// Asks the capture polyfill's worker whether a worker has a native
/// `MediaStreamTrackProcessor` (Safari does; Firefox does not).
async fn probe_worker(win: &Window, doc: &Document) -> bool {
    let Some(src) = doc
        .get_element_by_id("track-processor")
        .and_then(|e| e.get_attribute("src"))
    else {
        return false;
    };
    let Ok(worker) = Worker::new(&src) else {
        return false;
    };
    let w = worker.clone();
    let win = win.clone();
    let answer = js_sys::Promise::new(&mut |resolve: Function, _reject: Function| {
        let r = resolve.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            let data = e.data();
            let probe = Reflect::get(&data, &JsValue::from_str("type"))
                .ok()
                .and_then(|t| t.as_string())
                .is_some_and(|t| t == "probe");
            if probe {
                let ok = Reflect::get(&data, &JsValue::from_str("supported"))
                    .map(|v| v.is_truthy())
                    .unwrap_or(false);
                let _ = r.call1(&JsValue::NULL, &JsValue::from_bool(ok));
            }
        });
        w.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        on_message.forget();
        let r2 = resolve.clone();
        let timeout = Closure::once_into_js(move || {
            let _ = r2.call1(&JsValue::NULL, &JsValue::FALSE);
        });
        let _ = win
            .set_timeout_with_callback_and_timeout_and_arguments_0(timeout.unchecked_ref(), 3_000);
    });
    let msg = js_sys::Object::new();
    let _ = Reflect::set(
        &msg,
        &JsValue::from_str("type"),
        &JsValue::from_str("probe"),
    );
    let _ = worker.post_message(&msg);
    let ok = JsFuture::from(answer)
        .await
        .map(|v| v.is_truthy())
        .unwrap_or(false);
    worker.terminate();
    ok
}

// -------------------------------------------------------------------- DOM

fn el(doc: &Document, id: &str) -> Option<Element> {
    doc.get_element_by_id(id)
}

fn set_text(doc: &Document, id: &str, text: impl AsRef<str>) {
    if let Some(e) = el(doc, id) {
        e.set_text_content(Some(text.as_ref()));
    }
}

fn set_hidden(doc: &Document, id: &str, hidden: bool) {
    if let Some(e) = el(doc, id) {
        let _ = e.toggle_attribute_with_force("hidden", hidden);
    }
}

/// Speaks the language of the browser (`navigator.languages`, English when the page has none of
/// them) and tells the document, so the browser hyphenates, reads and spell checks it right.
fn choose_locale(win: &Window, doc: &Document) {
    let langs = win.navigator().languages();
    let tags: Vec<String> = langs.iter().filter_map(|v| v.as_string()).collect();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    let code = crate::strings::negotiate(&tags);
    crate::strings::set_locale(code);
    if let Some(root) = doc.document_element() {
        let _ = root.set_attribute("lang", code);
    }
}

fn fill_texts(doc: &Document) {
    doc.set_title(&Text::Title.get());
    for (id, t) in TEXTS {
        set_text(doc, id, t.get());
    }
    label_button(doc, "leave", Text::Leave);
}

/// An icon button's name, for a screen reader and the tooltip.
fn label_button(doc: &Document, id: &str, text: Text) {
    if let Some(b) = el(doc, id) {
        let label = text.get();
        let _ = b.set_attribute("aria-label", &label);
        let _ = b.set_attribute("title", &label);
    }
}

/// The end state: what happened and what to do now.
fn show_end(doc: &Document, o: Outcome) {
    set_text(doc, "done-title", o.title().get());
    set_text(doc, "done-msg", o.text().get());
    set_text(
        doc,
        "done-hint",
        o.hint().map(Text::get).unwrap_or_default(),
    );
    let action = o.action();
    set_hidden(doc, "done-action", action.is_none());
    if let Some(a) = action {
        set_text(doc, "done-action", a.text().get());
    }
}

/// Puts the page's address on the clipboard and says so in `status`. If it
/// cannot, `field` shows the address, selected, to copy by hand.
fn copy_link(win: &Window, doc: &Document, status: &'static str, field: &'static str) {
    let href = win.location().href().unwrap_or_default();
    let navigator = win.navigator();
    // An insecure origin has no clipboard at all.
    let written = Reflect::get(&navigator, &"clipboard".into())
        .is_ok_and(|c| !c.is_undefined())
        .then(|| JsFuture::from(navigator.clipboard().write_text(&href)));
    let doc = doc.clone();
    spawn_local(async move {
        let copied = match written {
            Some(w) => w.await.is_ok(),
            None => false,
        };
        let said = if copied {
            Text::LinkCopied
        } else {
            Text::CopyFailed
        };
        set_text(&doc, status, said.get());
        set_hidden(&doc, field, copied);
        if let Some(input) = el(&doc, field).and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            && !copied
        {
            input.set_value(&href);
            input.select();
        }
    });
}

/// The copy button of a browser that cannot join.
fn wire_copy(win: &Window, doc: &Document) {
    let Some(b) = el(doc, "copy-link") else {
        return;
    };
    let (w, d) = (win.clone(), doc.clone());
    let c = Closure::<dyn FnMut()>::new(move || copy_link(&w, &d, "copy-status", "copy-field"));
    let _ = b.add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
    c.forget();
}

const SECTIONS: &[&str] = &["s-unsupported", "s-setup", "s-wait", "s-call", "s-done"];

fn show_only(doc: &Document, id: &str) {
    for s in SECTIONS {
        set_hidden(doc, s, *s != id);
    }
}

fn show_unsupported(doc: &Document, missing: &[crate::support::Missing]) {
    show_only(doc, "s-unsupported");
    if let Some(list) = el(doc, "missing") {
        list.set_text_content(None);
        for m in missing {
            if let Ok(li) = doc.create_element("li") {
                li.set_text_content(Some(&m.text().get()));
                let _ = list.append_child(&li);
            }
        }
    }
}

fn on_click(app: &Rc<App>, id: &str, f: impl Fn(&Rc<App>) + 'static) {
    let Some(e) = el(&app.doc, id) else { return };
    let a = app.clone();
    let c = Closure::<dyn FnMut()>::new(move || f(&a));
    let _ = e.add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
    app.keep.borrow_mut().push(c);
}

fn wire(app: &Rc<App>) {
    if let Some(form) = el(&app.doc, "join-form") {
        // Enter in the name field submits; the page itself never navigates.
        let a = app.clone();
        let c = Closure::<dyn FnMut()>::new(move || {
            let name = el(&a.doc, "name")
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                .map(|i| i.value())
                .unwrap_or_default();
            dispatch(&a, Event::Join { name });
        });
        let _ = form.add_event_listener_with_callback("submit", c.as_ref().unchecked_ref());
        app.keep.borrow_mut().push(c);
        let prevent = Closure::<dyn FnMut(web_sys::Event)>::new(|e: web_sys::Event| {
            e.prevent_default();
        });
        let _ = form.add_event_listener_with_callback_and_bool(
            "submit",
            prevent.as_ref().unchecked_ref(),
            true,
        );
        prevent.forget();
    }
    on_click(app, "check", check_devices);
    // On the form a toggle asks for its device at once and previews it, so
    // the browser's prompt comes before the call, not after.
    on_click(app, "setup-mic", |a| {
        dispatch(a, Event::ToggleMic);
        sync_preview(a);
    });
    on_click(app, "setup-cam", |a| {
        dispatch(a, Event::ToggleCamera);
        sync_preview(a);
    });
    on_click(app, "mic", |a| dispatch(a, Event::ToggleMic));
    on_click(app, "cam", |a| dispatch(a, Event::ToggleCamera));
    on_click(app, "leave", |a| dispatch(a, Event::Leave));
    on_click(app, "wait-leave", |a| dispatch(a, Event::Leave));
    on_click(app, "done-action", |a| {
        let Phase::Done(o) = a.model.borrow().phase else {
            return;
        };
        match o.action() {
            // A fresh page: a new name form, and no keys left over.
            Some(EndAction::Rejoin | EndAction::TryAgain) => {
                let _ = a.win.location().reload();
            }
            Some(EndAction::CopyLink) => copy_link(&a.win, &a.doc, "done-copied", "done-field"),
            None => {}
        }
    });
    wire_webinar(app);
    on_click(app, "verify", |a| {
        a.verify_open.set(!a.verify_open.get());
        render_e2ee(a);
    });
    // Retry buttons live in the remote tiles; one listener for all of them.
    if let Some(tiles) = el(&app.doc, "tiles") {
        let a = app.clone();
        let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let retry = e
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .is_some_and(|t| t.class_list().contains("retry"));
            if retry {
                dispatch(&a, Event::RetryKeys);
            }
        });
        let _ = tiles.add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
        c.forget();
    }
}

/// The webinar controls: hand, reactions, the role notice and Q&A.
fn wire_webinar(app: &Rc<App>) {
    on_click(app, "hand", |a| dispatch(a, Event::ToggleHand));
    on_click(app, "notice-unmute", |a| {
        if !a.model.borrow().mic {
            dispatch(a, Event::ToggleMic);
        }
        dispatch(a, Event::DismissNotice);
    });
    on_click(app, "notice-camera", |a| {
        if !a.model.borrow().camera {
            dispatch(a, Event::ToggleCamera);
        }
        dispatch(a, Event::DismissNotice);
    });
    on_click(app, "notice-close", |a| dispatch(a, Event::DismissNotice));
    if let Some(bar) = el(&app.doc, "reaction-bar") {
        for emoji in REACTIONS {
            if let Ok(b) = app.doc.create_element("button") {
                b.set_class_name("plain");
                let _ = b.set_attribute("type", "button");
                let _ = b.set_attribute("data-emoji", emoji);
                b.set_text_content(Some(emoji));
                let _ = bar.append_child(&b);
            }
        }
        let a = app.clone();
        let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let emoji = e
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|t| t.get_attribute("data-emoji"));
            if let Some(emoji) = emoji {
                dispatch(&a, Event::React { emoji });
            }
        });
        let _ = bar.add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
        c.forget();
    }
    if let Some(form) = el(&app.doc, "ask-form") {
        let a = app.clone();
        let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            e.prevent_default();
            let text = el(&a.doc, "ask-text")
                .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
                .map(|t| t.value())
                .unwrap_or_default();
            let anonymous = el(&a.doc, "ask-anon")
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                .is_some_and(|i| i.checked());
            let now_ms = a.win.performance().map_or(0.0, |p| p.now());
            dispatch(
                &a,
                Event::Ask {
                    text,
                    anonymous,
                    now_ms,
                },
            );
        });
        let _ = form.add_event_listener_with_callback("submit", c.as_ref().unchecked_ref());
        c.forget();
    }
    // Upvote buttons live in the list; one listener for all of them.
    if let Some(list) = el(&app.doc, "questions") {
        let a = app.clone();
        let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let id = e
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|t| t.closest("button[data-q]").ok().flatten())
                .and_then(|b| b.get_attribute("data-q"));
            if let Some(question) = id {
                dispatch(&a, Event::Vote { question });
            }
        });
        let _ = list.add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
        c.forget();
    }
}

/// The webinar's part of the call view; all hidden in a meeting.
fn render_webinar(app: &Rc<App>, m: &Model) {
    let doc = &app.doc;
    let webinar = m.is_webinar();
    let attendee = m.attendee();
    let w = &m.webinar;
    // The audience neither sends nor shows itself.
    for id in ["mic", "cam", "self-tile"] {
        set_hidden(doc, id, attendee);
    }
    set_hidden(doc, "hand", !webinar);
    set_hidden(doc, "webinar", !webinar);
    set_hidden(doc, "qa", !webinar);
    // The label says what a press does; the pressed state that it is up.
    toggle_button(doc, "hand", w.hand, Text::LowerHand, Text::RaiseHand);
    set_text(
        doc,
        "t-people-call",
        if webinar {
            Text::OnStage.get()
        } else {
            Text::People.get()
        },
    );
    let audience = w
        .attendees
        .filter(|_| webinar)
        .map(|n| format!("{} · {}", Text::Live.get(), Text::Watching.with_count(n)));
    set_text(doc, "audience", audience.as_deref().unwrap_or(""));
    set_hidden(doc, "audience", audience.is_none());
    match w.notice {
        Some(n) => {
            set_text(doc, "notice-msg", n.text().get());
            set_hidden(doc, "notice", false);
            set_hidden(doc, "notice-unmute", n != Notice::OnStage);
            set_hidden(doc, "notice-camera", n != Notice::OnStage);
        }
        None => set_hidden(doc, "notice", true),
    }
    set_text(
        doc,
        "ask-error",
        w.qa_error.map(|e| e.text().get()).unwrap_or_default(),
    );
    let questions = sorted(&w.questions);
    set_hidden(doc, "no-questions", !questions.is_empty());
    let Some(list) = el(doc, "questions") else {
        return;
    };
    list.set_text_content(None);
    for q in questions {
        let Ok(li) = doc.create_element("li") else {
            continue;
        };
        let state = match q.state {
            QuestionState::Open => "open",
            QuestionState::Answered => "answered",
            QuestionState::Dismissed => "dismissed",
        };
        let _ = li.set_attribute("data-state", state);
        if let Ok(vote) = doc.create_element("button") {
            vote.set_class_name("plain");
            let _ = vote.set_attribute("type", "button");
            let _ = vote.set_attribute("data-q", &q.id);
            let _ = vote.set_attribute("aria-pressed", if q.voted { "true" } else { "false" });
            let _ = vote.set_attribute(
                "aria-label",
                &format!("{} ({})", Text::Upvote.get(), q.votes),
            );
            vote.set_text_content(Some(&format!("▲ {}", q.votes)));
            if q.mine || q.state != QuestionState::Open {
                let _ = vote.set_attribute("disabled", "");
            }
            let _ = li.append_child(&vote);
        }
        if let Ok(body) = doc.create_element("div") {
            body.set_class_name("q-body");
            body.set_text_content(Some(&q.text));
            let who = if q.mine {
                Some(Text::You.get().to_owned())
            } else if q.anonymous {
                Some(Text::Anonymous.get().to_owned())
            } else {
                q.author.as_deref().and_then(|u| m.name_of(u))
            };
            let mut meta: Vec<String> = who.into_iter().collect();
            match q.state {
                QuestionState::Answered => meta.push(Text::Answered.get().to_owned()),
                QuestionState::Dismissed => meta.push(Text::Dismissed.get().to_owned()),
                QuestionState::Open => {}
            }
            if !meta.is_empty()
                && let Ok(small) = doc.create_element("small")
            {
                small.set_class_name("q-meta");
                small.set_text_content(Some(&meta.join(" · ")));
                let _ = body.append_child(&small);
            }
            let _ = li.append_child(&body);
        }
        let _ = list.append_child(&li);
    }
}

/// The summed reactions, shown for a moment.
fn show_reactions(app: &Rc<App>) {
    let doc = &app.doc;
    let (text, seq) = {
        let m = app.model.borrow();
        let parts: Vec<String> = m
            .webinar
            .reactions
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(e, n)| format!("{e} {n}"))
            .collect();
        (parts.join("  "), m.webinar.reactions_seq)
    };
    let Some(p) = el(doc, "reactions") else {
        return;
    };
    p.set_text_content(None);
    // A new element each time, so the animation starts again.
    if let Ok(burst) = doc.create_element("span") {
        burst.set_class_name("burst");
        burst.set_text_content(Some(&text));
        let _ = p.append_child(&burst);
    }
    set_hidden(doc, "reactions", false);
    if let Some(old) = app.reactions_timer.take() {
        app.win.clear_timeout_with_handle(old);
    }
    let a = app.clone();
    let c = Closure::once_into_js(move || {
        a.reactions_timer.set(None);
        if a.model.borrow().webinar.reactions_seq == seq {
            set_hidden(&a.doc, "reactions", true);
        }
    });
    if let Ok(id) = app
        .win
        .set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), REACTIONS_MS)
    {
        app.reactions_timer.set(Some(id));
    }
}

fn render(app: &Rc<App>) {
    let m = app.model.borrow();
    let doc = &app.doc;
    let section = match m.phase {
        Phase::Setup | Phase::Joining => "s-setup",
        Phase::Waiting => "s-wait",
        Phase::Connecting | Phase::InCall => "s-call",
        Phase::Done(_) => "s-done",
    };
    // The button that was focused (Leave) goes away with its view.
    let ending = matches!(m.phase, Phase::Done(_))
        && el(doc, "s-done").is_some_and(|e| e.has_attribute("hidden"));
    show_only(doc, section);
    set_text(
        doc,
        "name-error",
        m.name_error.map(|e| e.text().get()).unwrap_or_default(),
    );
    set_text(
        doc,
        "join-error",
        m.join_error.map(|e| e.text().get()).unwrap_or_default(),
    );
    let joining = m.phase == Phase::Joining;
    if let Some(b) = el(doc, "join").and_then(|e| e.dyn_into::<HtmlButtonElement>().ok()) {
        b.set_disabled(joining);
        b.set_text_content(Some(&m.join_text().get()));
    }
    for id in ["setup-mic", "mic"] {
        icon_toggle(doc, id, m.mic, Text::MicOn, Text::MicOff);
    }
    for id in ["setup-cam", "cam"] {
        icon_toggle(doc, id, m.camera, Text::CameraOn, Text::CameraOff);
    }
    render_self(doc, &m);
    let securing = m.securing_notice().map(Text::get);
    set_text(
        doc,
        "securing-note",
        securing.as_deref().unwrap_or_default(),
    );
    set_hidden(doc, "securing-note", securing.is_none());
    set_text(
        doc,
        "call-status",
        match m.phase {
            Phase::Connecting => Text::Connecting.get(),
            Phase::InCall => Text::InCall.get(),
            _ => String::new(),
        },
    );
    if let Phase::Done(o) = m.phase {
        show_end(doc, o);
        // Focus on the title reads it and, described by it, what happened.
        if ending
            && let Some(title) =
                el(doc, "done-title").and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = title.focus();
        }
    }
    for list in ["people", "people-call"] {
        if let Some(ul) = el(doc, list) {
            ul.set_text_content(None);
            for p in &m.participants {
                if let Ok(li) = doc.create_element("li") {
                    li.set_text_content(Some(&crate::model::label(p)));
                    let _ = ul.append_child(&li);
                }
            }
        }
    }
    render_webinar(app, &m);
    let phase = m.phase;
    drop(m);
    render_e2ee(app);
    match phase {
        Phase::InCall => start_tick(app),
        _ => stop_tick(app),
    }
    // Waiting, the microphone and camera are off, as the page says.
    if !matches!(phase, Phase::Setup | Phase::Joining) {
        stop_preview(app);
    }
}

fn icon_toggle(doc: &Document, id: &str, on: bool, yes: Text, no: Text) {
    label_button(doc, id, if on { yes } else { no });
    if let Some(b) = el(doc, id) {
        let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
    }
}

/// The own tile: initials without a camera, a mark when muted.
fn render_self(doc: &Document, m: &Model) {
    let name = el(doc, "name")
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|i| i.value())
        .unwrap_or_default();
    let mic = if m.mic { Mic::On } else { Mic::Off };
    let state = tile_state(&name, mic, m.camera, false);
    set_text(doc, "self-avatar", state.initials.as_deref().unwrap_or(""));
    set_hidden(doc, "self-avatar", state.initials.is_none());
    set_hidden(doc, "self-muted", !state.muted);
    label_button(doc, "self-muted", Text::MicOff);
}

fn toggle_button(doc: &Document, id: &str, on: bool, yes: Text, no: Text) {
    if let Some(b) = el(doc, id) {
        b.set_text_content(Some(&if on { yes.get() } else { no.get() }));
        let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
    }
}

// ------------------------------------------------------------- dispatch

/// Runs one event through the model, draws, then carries out the effects.
fn dispatch(app: &Rc<App>, ev: Event) {
    let effects = app.model.borrow_mut().update(ev);
    render(app);
    for e in effects {
        run(app, e);
    }
}

/// Library callbacks can fire while the library is busy; the event waits
/// for the current task to finish.
fn post(app: &Rc<App>, ev: Event) {
    let a = app.clone();
    spawn_local(async move { dispatch(&a, ev) });
}

fn run(app: &Rc<App>, e: Effect) {
    match e {
        Effect::PostEntry { name } => post_entry(app, name),
        Effect::OpenSocket { secret } => open_socket(app, secret),
        Effect::CloseSocket => close_socket(app),
        Effect::ConnectMedia {
            user_id,
            meeting_id,
            attempt,
        } => connect_media(app, user_id, meeting_id, attempt.kind, attempt.url),
        Effect::DisconnectMedia => {
            disconnect_media(app);
            // Only when the call is over for this page do its keys go
            // (zeroised); a reconnect keeps them and their counters.
            if matches!(app.model.borrow().phase, Phase::Done(_)) {
                end_e2ee(app);
            }
        }
        Effect::SetMic(on) => set_mic(app, on),
        Effect::SetCamera(on) => set_camera(app, on),
        Effect::Send(frame) => {
            if let (Some(s), Ok(text)) =
                (app.socket.borrow().as_ref(), serde_json::to_string(&frame))
            {
                let _ = s.ws.send_with_str(&text);
            }
        }
        Effect::AskMicrophone => {
            // On stage, muted: the microphone is asked for now, so Unmute
            // works at once; the camera when the guest turns it on.
            let a = app.clone();
            spawn_local(async move {
                let _ = grant(&a, true, false).await;
                a.devices.borrow_mut().load();
            });
        }
        Effect::ShowReactions => show_reactions(app),
        Effect::QuestionSent => {
            if let Some(t) =
                el(&app.doc, "ask-text").and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
            {
                t.set_value("");
            }
        }
        Effect::StartE2ee { call, group_id } => start_e2ee(app, &call, &group_id),
        Effect::WaitForKeys => {
            let a = app.clone();
            let c = Closure::once_into_js(move || {
                a.keys_wait.set(None);
                dispatch(&a, Event::KeysTimeout);
            });
            if let Some(old) = app.keys_wait.take() {
                app.win.clear_timeout_with_handle(old);
            }
            if let Ok(id) = app
                .win
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    c.unchecked_ref(),
                    KEYS_WAIT.as_millis() as i32,
                )
            {
                app.keys_wait.set(Some(id));
            }
        }
        Effect::E2ee(frame) => {
            let actions = match (app.e2ee.borrow_mut().as_mut(), frame) {
                (Some(s), CallGuestFrame::E2eeWelcome { epoch, welcome, .. }) => {
                    s.welcome(epoch, &welcome)
                }
                (Some(s), CallGuestFrame::E2eeCommit { epoch, commit, .. }) => {
                    s.commit(epoch, &commit)
                }
                _ => vec![],
            };
            e2ee_actions(app, actions);
        }
        Effect::E2eeReconnected => {
            let actions = app
                .e2ee
                .borrow_mut()
                .as_mut()
                .map(|s| s.reconnected())
                .unwrap_or_default();
            e2ee_actions(app, actions);
        }
        Effect::RejoinGroup => {
            let actions = app
                .e2ee
                .borrow_mut()
                .as_mut()
                .map(|s| s.retry())
                .unwrap_or_default();
            e2ee_actions(app, actions);
        }
    }
}

// ------------------------------------------------------------ encryption

/// The media client's frame hook: whatever frame keys the call has now
/// (none: every frame refused, nothing sent, nothing played; D 11.4).
struct PageCrypto(Rc<RefCell<Option<Rc<FrameKeys>>>>);

/// The hook's error for a refusal of the frame keys.
fn hook_error(r: crate::e2ee::Refusal) -> videocall_client::crypto::FrameCryptoError {
    match r {
        crate::e2ee::Refusal::Held => videocall_client::crypto::FrameCryptoError::Held,
        crate::e2ee::Refusal::Refused => videocall_client::crypto::FrameCryptoError::Refused,
    }
}

impl videocall_client::crypto::FrameCrypto for PageCrypto {
    fn seal(
        &self,
        sender: &[u8],
        packet: &videocall_types::protos::media_packet::MediaPacket,
    ) -> Result<Vec<u8>, videocall_client::crypto::FrameCryptoError> {
        match self.0.borrow().as_ref() {
            Some(k) => k.seal(sender, packet).map_err(hook_error),
            None => Err(videocall_client::crypto::FrameCryptoError::Refused),
        }
    }

    fn open(
        &self,
        packet: &videocall_types::protos::packet_wrapper::PacketWrapper,
        media: &videocall_types::protos::media_packet::MediaPacket,
    ) -> Result<Vec<u8>, videocall_client::crypto::FrameCryptoError> {
        match self.0.borrow().as_ref() {
            Some(k) => k.open(packet, media).map_err(hook_error),
            None => Err(videocall_client::crypto::FrameCryptoError::Refused),
        }
    }
}

/// A new MLS session for `group_id` with a fresh identity and new frame
/// keys (a different group has different keys, so no nonce repeats).
fn start_e2ee(app: &Rc<App>, call: &str, group_id: &[u8]) {
    end_e2ee(app);
    let keys = Rc::new(FrameKeys::new(Box::new(page_clock)));
    let a = app.clone();
    keys.set_on_hold(Box::new(move || {
        let a = a.clone();
        spawn_local(async move { arm_deadline(&a) });
    }));
    *app.keys.borrow_mut() = Some(keys.clone());
    let guest = app.model.borrow().guest_id.clone().unwrap_or_default();
    let server = format!("{}{}", app.origin, app.place.base);
    match GuestE2ee::start(&guest, call, &server, group_id, keys) {
        Ok((session, actions)) => {
            *app.e2ee.borrow_mut() = Some(session);
            e2ee_actions(app, actions);
        }
        // No identity could be made: the wait for keys ends the call.
        Err(e) => log::warn!("no call identity: {e}"),
    }
}

/// The session is over: keys zeroised, timers gone.
fn end_e2ee(app: &Rc<App>) {
    app.e2ee.borrow_mut().take();
    if let Some(k) = app.keys.borrow_mut().take() {
        k.clear();
    }
    if let Some((id, _)) = app.deadline.take() {
        app.win.clear_timeout_with_handle(id);
    }
    if let Some(id) = app.keys_wait.take() {
        app.win.clear_timeout_with_handle(id);
    }
}

fn e2ee_actions(app: &Rc<App>, actions: Vec<Action>) {
    for a in actions {
        match a {
            Action::Send(text) => {
                if let Some(s) = app.socket.borrow().as_ref() {
                    let _ = s.ws.send_with_str(&text);
                }
            }
            Action::Release(packets) => {
                if let Some(m) = app.media.borrow().as_ref() {
                    for p in packets {
                        m.client.deliver_media(p);
                    }
                }
            }
            Action::Secured => {
                if let Some(id) = app.keys_wait.take() {
                    app.win.clear_timeout_with_handle(id);
                }
                post(app, Event::Secured);
            }
            Action::Removed => post(app, Event::GroupRemoved),
        }
    }
    arm_deadline(app);
    render_e2ee(app);
}

/// Arms one timer for the frame keys' next deadline (a held frame or the
/// previous epoch's keys running out), unless one is armed for no later.
fn arm_deadline(app: &Rc<App>) {
    let Some(keys) = app.keys.borrow().clone() else {
        return;
    };
    let Some(at) = keys.next_deadline() else {
        return;
    };
    let at_ms = at.as_secs_f64() * 1000.0;
    if let Some((id, armed)) = app.deadline.get() {
        if armed <= at_ms {
            return;
        }
        app.win.clear_timeout_with_handle(id);
        app.deadline.set(None);
    }
    let now_ms = page_clock().as_secs_f64() * 1000.0;
    let delay = (at_ms - now_ms).max(0.0).ceil() as i32 + 1;
    let a = app.clone();
    let c = Closure::once_into_js(move || {
        a.deadline.set(None);
        if let Some(k) = a.keys.borrow().clone() {
            k.expire();
        }
        arm_deadline(&a);
    });
    if let Ok(id) = app
        .win
        .set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), delay)
    {
        app.deadline.set(Some((id, at_ms)));
    }
}

/// The encryption mark, the Verify panel and the own tile's state.
fn render_e2ee(app: &Rc<App>) {
    let doc = &app.doc;
    let protection = app.model.borrow().protection;
    let (mark, hidden) = match protection {
        Protection::Unknown => (String::new(), true),
        Protection::Plain => (Text::NotEncrypted.get(), false),
        Protection::Securing => (Text::Securing.get(), false),
        Protection::Secured => (Text::Encrypted.get(), false),
    };
    set_text(doc, "e2ee-mark", mark);
    set_hidden(doc, "e2ee-mark", hidden);
    if let Some(e) = el(doc, "e2ee-mark") {
        let state = match protection {
            Protection::Secured => "on",
            Protection::Securing => "securing",
            Protection::Plain => "off",
            Protection::Unknown => "",
        };
        let _ = e.set_attribute("data-state", state);
        // Counts for the smoke test: frames opened and refused.
        if let Some(k) = app.keys.borrow().as_ref() {
            let (opened, refused) = k.totals();
            let _ = e.set_attribute("data-opened", &opened.to_string());
            let _ = e.set_attribute("data-refused", &refused.to_string());
        }
    }
    set_text(
        doc,
        "self-status",
        if protection == Protection::Securing {
            Text::Securing.get()
        } else {
            String::new()
        },
    );
    let session = app.e2ee.borrow();
    let code = session.as_ref().and_then(|s| s.safety_code());
    let secured = protection == Protection::Secured && code.is_some();
    set_hidden(doc, "verify", !secured);
    let open = secured && app.verify_open.get();
    set_hidden(doc, "verify-panel", !open);
    if let Some(b) = el(doc, "verify") {
        b.set_text_content(Some(&if open {
            Text::HideVerify.get()
        } else {
            Text::Verify.get()
        }));
        let _ = b.set_attribute("aria-expanded", if open { "true" } else { "false" });
    }
    if let (Some(code), Some(s)) = (code, session.as_ref()) {
        let symbols: Vec<&str> = code.emoji.iter().map(|e| e.symbol).collect();
        let names: Vec<&str> = code.emoji.iter().map(|e| e.name).collect();
        set_text(doc, "safety-emoji", &symbols.join(" "));
        set_text(doc, "safety-names", &names.join(", "));
        set_text(doc, "safety-digits", &code.digits);
        set_text(doc, "fingerprint", &s.fingerprint());
    }
}

// ---------------------------------------------------------- entry route

fn post_entry(app: &Rc<App>, name: String) {
    let a = app.clone();
    spawn_local(async move {
        let ev = match entry(&a, &name).await {
            Ok(ev) => ev,
            Err(_) => Event::JoinRefused(crate::model::Refusal::Network),
        };
        dispatch(&a, ev);
    });
}

async fn entry(app: &App, name: &str) -> Result<Event, JsValue> {
    let url = crate::model::entry_url(&app.origin, &app.place);
    let init = RequestInit::new();
    init.set_method("POST");
    // No cookie goes with it: the guest page has no use for any account.
    init.set_credentials(RequestCredentials::Omit);
    init.set_mode(RequestMode::SameOrigin);
    let headers = web_sys::Headers::new()?;
    headers.set("content-type", "application/json")?;
    init.set_headers(&headers);
    let body = serde_json::json!({ "display_name": name }).to_string();
    init.set_body(&JsValue::from_str(&body));
    let resp: Response = JsFuture::from(app.win.fetch_with_str_and_init(&url, &init))
        .await?
        .dyn_into()?;
    let text = JsFuture::from(resp.text()?)
        .await?
        .as_string()
        .unwrap_or_default();
    if resp.status() == 201 {
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        match (v["guest_id"].as_str(), v["guest_secret"].as_str()) {
            (Some(g), Some(s)) => Ok(Event::JoinAccepted {
                guest_id: g.to_owned(),
                guest_secret: s.to_owned(),
            }),
            _ => Ok(Event::JoinRefused(crate::model::Refusal::Network)),
        }
    } else {
        Ok(Event::JoinRefused(refusal(resp.status(), &text)))
    }
}

// ---------------------------------------------------------- guest socket

fn open_socket(app: &Rc<App>, secret: String) {
    close_socket(app);
    let generation = app.socket_gen.get() + 1;
    app.socket_gen.set(generation);
    let Some(url) = crate::model::socket_url(&app.origin, &app.place) else {
        post(app, Event::SocketClosed { code: 4021 });
        return;
    };
    let ws = match WebSocket::new(&url) {
        Ok(ws) => ws,
        Err(_) => {
            post(app, Event::SocketClosed { code: 1006 });
            return;
        }
    };
    let hello = serde_json::to_string(&CallGuestHello {
        guest_secret: secret,
    })
    .unwrap_or_default();
    let w = ws.clone();
    let open = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        let _ = w.send_with_str(&hello);
    });
    let a = app.clone();
    let message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        if a.socket_gen.get() != generation {
            return;
        }
        if let Some(t) = e.data().as_string() {
            for ev in parse_events(&t) {
                post(&a, ev);
            }
        }
    });
    let a = app.clone();
    let close = Closure::<dyn FnMut(CloseEvent)>::new(move |e: CloseEvent| {
        if a.socket_gen.get() != generation {
            return;
        }
        post(&a, Event::SocketClosed { code: e.code() });
    });
    ws.set_onopen(Some(open.as_ref().unchecked_ref()));
    ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
    ws.set_onclose(Some(close.as_ref().unchecked_ref()));
    *app.socket.borrow_mut() = Some(Socket {
        ws,
        _open: open,
        _message: message,
        _close: close,
    });
}

fn close_socket(app: &Rc<App>) {
    app.socket_gen.set(app.socket_gen.get() + 1);
    if let Some(s) = app.socket.borrow_mut().take() {
        s.ws.set_onopen(None);
        s.ws.set_onmessage(None);
        s.ws.set_onclose(None);
        let _ = s.ws.close();
    }
}

// --------------------------------------------------------------- devices

fn check_devices(app: &Rc<App>) {
    let (mic, cam) = {
        let m = app.model.borrow();
        (m.mic, m.camera)
    };
    if !mic {
        dispatch(app, Event::ToggleMic);
    }
    if !cam {
        dispatch(app, Event::ToggleCamera);
    }
    sync_preview(app);
}

/// Previews what the form has on (asking the browser for it), or nothing.
/// A device the browser refuses is turned back off.
fn sync_preview(app: &Rc<App>) {
    let (mic, cam) = {
        let m = app.model.borrow();
        (m.mic, m.camera)
    };
    let generation = app.preview_gen.get() + 1;
    app.preview_gen.set(generation);
    stop_preview(app);
    if !mic && !cam {
        set_text(&app.doc, "devices-msg", "");
        return;
    }
    let a = app.clone();
    spawn_local(async move {
        let ok = start_preview(&a, generation, mic, cam).await.is_ok();
        if a.preview_gen.get() != generation {
            return;
        }
        dispatch(&a, Event::Devices { ok });
        set_text(
            &a.doc,
            "devices-msg",
            if ok {
                Text::DevicesOk.get()
            } else {
                Text::DevicesBlocked.get()
            },
        );
        if ok {
            // With permission given the device list has ids; the call uses
            // the browser's default devices.
            a.devices.borrow_mut().load();
        } else {
            let (mic, cam) = {
                let m = a.model.borrow();
                (m.mic, m.camera)
            };
            if mic {
                dispatch(&a, Event::ToggleMic);
            }
            if cam {
                dispatch(&a, Event::ToggleCamera);
            }
        }
    });
}

/// Asks for the microphone and or camera and lets go of them at once.
async fn grant(app: &App, audio: bool, video: bool) -> Result<(), JsValue> {
    let devices = app.win.navigator().media_devices()?;
    let c = MediaStreamConstraints::new();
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

async fn start_preview(
    app: &Rc<App>,
    generation: u32,
    audio: bool,
    video: bool,
) -> Result<(), JsValue> {
    let devices = app.win.navigator().media_devices()?;
    let c = MediaStreamConstraints::new();
    c.set_audio(&JsValue::from_bool(audio));
    c.set_video(&JsValue::from_bool(video));
    let stream: MediaStream = JsFuture::from(devices.get_user_media_with_constraints(&c)?)
        .await?
        .dyn_into()?;
    // A newer request, or the form left the screen, while the browser asked.
    let setup = matches!(app.model.borrow().phase, Phase::Setup | Phase::Joining);
    if app.preview_gen.get() != generation || !setup {
        for t in stream.get_tracks().iter() {
            if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
                t.stop();
            }
        }
        return Ok(());
    }
    if let Some(v) = el(&app.doc, "preview").and_then(|e| e.dyn_into::<HtmlVideoElement>().ok()) {
        v.set_src_object(Some(&stream));
        let _ = v.play();
    }
    set_hidden(&app.doc, "preview", !video);
    set_hidden(&app.doc, "level", !audio);
    // A level meter shows the microphone works; it runs only while the
    // form is on screen.
    let context = if audio {
        AudioContext::new().ok()
    } else {
        None
    };
    if let Some(ctx) = &context {
        let source = ctx.create_media_stream_source(&stream)?;
        let analyser = ctx.create_analyser()?;
        analyser.set_fft_size(512);
        source.connect_with_audio_node(&analyser)?;
        meter(app, analyser);
    }
    *app.preview.borrow_mut() = Some(Preview { stream, context });
    Ok(())
}

/// A `requestAnimationFrame` callback that schedules itself.
type FrameLoop = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

fn meter(app: &Rc<App>, analyser: AnalyserNode) {
    let a = app.clone();
    let f: FrameLoop = Rc::new(RefCell::new(None));
    let g = f.clone();
    let mut buf = vec![0f32; 512];
    *g.borrow_mut() = Some(Closure::<dyn FnMut()>::new(move || {
        if a.preview.borrow().is_none() {
            f.borrow_mut().take();
            return;
        }
        analyser.get_float_time_domain_data(&mut buf);
        let rms = (buf.iter().map(|x| x * x).sum::<f32>() / buf.len() as f32).sqrt();
        let pct = (rms * 400.0).clamp(0.0, 100.0);
        // A <meter> value, not an inline style the page's policy refuses.
        if let Some(bar) = el(&a.doc, "level") {
            let _ = bar.set_attribute("value", &format!("{pct:.0}"));
        }
        if let Some(cb) = f.borrow().as_ref() {
            let _ = a.win.request_animation_frame(cb.as_ref().unchecked_ref());
        }
    }));
    if let Some(cb) = g.borrow().as_ref() {
        let _ = app.win.request_animation_frame(cb.as_ref().unchecked_ref());
    }
}

fn stop_preview(app: &Rc<App>) {
    let Some(p) = app.preview.borrow_mut().take() else {
        return;
    };
    for t in p.stream.get_tracks().iter() {
        if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
            t.stop();
        }
    }
    if let Some(ctx) = p.context {
        let _ = ctx.close();
    }
    if let Some(v) = el(&app.doc, "preview").and_then(|e| e.dyn_into::<HtmlVideoElement>().ok()) {
        v.set_src_object(None);
    }
    set_hidden(&app.doc, "preview", true);
    set_hidden(&app.doc, "level", true);
}

// ----------------------------------------------------------------- media

fn connect_media(app: &Rc<App>, user_id: String, meeting_id: String, kind: Transport, url: String) {
    disconnect_media(app);
    let generation = app.media_gen.get() + 1;
    app.media_gen.set(generation);
    let current = {
        let a = app.clone();
        move || a.media_gen.get() == generation
    };
    let (websocket_urls, webtransport_urls) = match kind {
        Transport::WebSocket => (vec![url], vec![]),
        Transport::WebTransport => (vec![], vec![url]),
    };
    let on_connected = {
        let (a, cur) = (app.clone(), current.clone());
        Callback::from(move |_| {
            if cur() {
                post(&a, Event::MediaConnected);
            }
        })
    };
    let on_lost = {
        let (a, cur) = (app.clone(), current.clone());
        Callback::from(move |_: JsValue| {
            if cur() {
                post(&a, Event::MediaLost);
            }
        })
    };
    let on_added = {
        let (a, cur) = (app.clone(), current.clone());
        Callback::from(move |sid: String| {
            if cur() {
                add_tile(&a, &sid);
            }
        })
    };
    let on_removed = {
        let (a, cur) = (app.clone(), current.clone());
        Callback::from(move |sid: String| {
            if cur() {
                remove_tile(&a, &sid);
            }
        })
    };
    // Frame encryption (design doc 2026-11-27-call-e2ee-design.md, 8.2): on
    // whenever the call is encrypted, with no clear fallback: until keys
    // arrive nothing is sent and frames are held, then dropped.
    let encrypted = app.model.borrow().protection != Protection::Plain;
    let opts = VideoCallClientOptions {
        frame_crypto: encrypted.then(|| {
            FrameCryptoHandle::new(Rc::new(PageCrypto(app.keys.clone()))
                as Rc<dyn videocall_client::crypto::FrameCrypto>)
        }),
        enable_webtransport: kind == Transport::WebTransport,
        on_peer_added: on_added,
        on_peer_first_frame: Callback::noop(),
        on_peer_removed: Some(on_removed),
        get_peer_video_canvas_id: Callback::from(|sid: String| format!("v-{sid}")),
        get_peer_screen_canvas_id: Callback::from(|sid: String| format!("s-{sid}")),
        user_id,
        meeting_id,
        websocket_urls,
        webtransport_urls,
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
    let mut camera = CameraEncoder::new(client.clone(), SELF_VIEW, CAMERA_KBPS, Callback::noop());
    camera.set_force_keyframe_flag(client.force_camera_keyframe_flag());
    let mic = create_microphone_encoder(
        client.clone(),
        MIC_KBPS,
        Callback::noop(),
        Callback::noop(),
        None,
    );
    listen_levels(app, &client, generation);
    let failed = client.connect().is_err();
    *app.media.borrow_mut() = Some(Media {
        client,
        camera,
        mic,
    });
    if failed {
        post(app, Event::MediaLost);
        return;
    }
    // A transport that never answers (a blocked UDP port, a certificate the
    // browser refuses) counts as lost.
    let a = app.clone();
    let cur = current;
    let timeout = Closure::once_into_js(move || {
        if cur() && a.model.borrow().phase == Phase::Connecting {
            dispatch(&a, Event::MediaLost);
        }
    });
    let _ = app
        .win
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            CONNECT_WAIT_MS,
        );
}

/// Milliseconds since the page loaded, as the frame keys' monotonic clock.
fn page_clock() -> std::time::Duration {
    let ms = web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now());
    std::time::Duration::from_secs_f64(ms.max(0.0) / 1000.0)
}

/// The library's own event bus. Each remote audio decoder publishes a
/// `peer_speaking` event when its level or speaking state changes, drawn as
/// an outline and a `data-level` on the tile; `peer_status` says what a peer
/// sends ([`PeerReports`]). Ends with the media.
fn listen_levels(app: &Rc<App>, client: &VideoCallClient, generation: u32) {
    let mut rx = client.subscribe_global_diagnostics();
    let a = app.clone();
    spawn_local(async move {
        loop {
            // The bus drops its oldest events when a receiver falls behind;
            // that receiver is then told how many it missed, and goes on.
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(async_broadcast::RecvError::Overflowed(_)) => continue,
                Err(async_broadcast::RecvError::Closed) => break,
            };
            if a.media_gen.get() != generation {
                break;
            }
            if ev.subsystem == "peer_status" {
                note_status(&a, &ev.metrics);
                continue;
            }
            if ev.subsystem != "peer_speaking" {
                continue;
            }
            let (mut peer, mut speaking, mut level) = (None, false, 0.0);
            for m in &ev.metrics {
                match (m.name, &m.value) {
                    ("to_peer", MetricValue::Text(t)) => peer = Some(t.clone()),
                    ("speaking", MetricValue::U64(v)) => speaking = *v != 0,
                    ("audio_level", MetricValue::F64(v)) => level = *v,
                    _ => {}
                }
            }
            let Some(peer) = peer else { continue };
            if let Some(tile) = a.tiles.borrow().get(&peer) {
                let _ = tile.el.set_attribute("data-level", &format!("{level:.3}"));
                let _ = tile.el.class_list().toggle_with_force("speaking", speaking);
            }
        }
    });
}

fn note_status(app: &App, metrics: &[Metric]) {
    let (mut peer, mut flags) = (None, [false; 3]);
    for m in metrics {
        match (m.name, &m.value) {
            ("to_peer", MetricValue::Text(t)) => peer = Some(t),
            ("audio_enabled", MetricValue::U64(v)) => flags[0] = *v != 0,
            ("video_enabled", MetricValue::U64(v)) => flags[1] = *v != 0,
            ("screen_enabled", MetricValue::U64(v)) => flags[2] = *v != 0,
            _ => {}
        }
    }
    let [audio, video, screen] = flags;
    let Some(peer) = peer else { return };
    if let Some(tile) = app.tiles.borrow_mut().get_mut(peer) {
        tile.reports.note(audio, video, screen);
    }
}

fn disconnect_media(app: &Rc<App>) {
    app.media_gen.set(app.media_gen.get() + 1);
    if let Some(mut m) = app.media.borrow_mut().take() {
        m.camera.set_enabled(false);
        m.camera.stop();
        m.mic.set_enabled(false);
        m.mic.stop();
        let _ = m.client.disconnect();
    }
    for (_, tile) in std::mem::take(&mut *app.tiles.borrow_mut()) {
        tile.el.remove();
    }
}

/// The device to use, or `None` while the list is not loaded yet: then the
/// list is loaded and `on_loaded` applies the toggles again. An encoder with
/// no device never starts, so it must not be started before.
fn device(app: &Rc<App>, id: String, pending: &Cell<bool>) -> Option<String> {
    if id.is_empty() {
        let asked = app.mic_pending.get() || app.cam_pending.get();
        pending.set(true);
        if asked {
            return None;
        }
        // Device ids stay empty until the page may use the devices: ask
        // (the guest may have skipped the check), then list them.
        let a = app.clone();
        spawn_local(async move {
            let _ = grant(&a, true, true).await;
            a.devices.borrow_mut().load();
        });
        None
    } else {
        pending.set(false);
        Some(id)
    }
}

fn set_mic(app: &Rc<App>, on: bool) {
    let id = app.devices.borrow().audio_inputs.selected();
    let mut media = app.media.borrow_mut();
    let Some(m) = media.as_mut() else { return };
    if on {
        let Some(id) = device(app, id, &app.mic_pending) else {
            return;
        };
        m.mic.select(id);
        m.mic.set_enabled(true);
        m.mic.start();
    } else {
        m.mic.set_enabled(false);
        m.mic.stop();
    }
    m.client.set_audio_enabled(on);
}

fn set_camera(app: &Rc<App>, on: bool) {
    let id = app.devices.borrow().video_inputs.selected();
    let mut media = app.media.borrow_mut();
    let Some(m) = media.as_mut() else { return };
    if on {
        let Some(id) = device(app, id, &app.cam_pending) else {
            return;
        };
        m.camera.select(id);
        m.camera.set_enabled(true);
        m.camera.start();
    } else {
        m.camera.set_enabled(false);
        m.camera.stop();
    }
    m.client.set_video_enabled(on);
    set_hidden(&app.doc, SELF_VIEW, !on);
}

fn add_tile(app: &Rc<App>, sid: &str) {
    if app.tiles.borrow().contains_key(sid) {
        return;
    }
    let doc = &app.doc;
    let Some(grid) = el(doc, "tiles") else { return };
    let Ok(tile) = doc.create_element("figure") else {
        return;
    };
    tile.set_class_name("tile");
    let canvas = |id: String, hidden: bool| -> Option<HtmlCanvasElement> {
        let c = doc.create_element("canvas").ok()?;
        c.set_id(&id);
        if hidden {
            let _ = c.set_attribute("hidden", "");
        }
        let _ = tile.append_child(&c);
        c.dyn_into().ok()
    };
    canvas(format!("v-{sid}"), false);
    canvas(format!("s-{sid}"), true);
    let part = |tag: &str, class: &str| -> Option<Element> {
        let e = doc.create_element(tag).ok()?;
        e.set_class_name(class);
        Some(e)
    };
    if let Some(avatar) = part("div", "avatar") {
        let _ = avatar.set_attribute("aria-hidden", "true");
        let _ = avatar.set_attribute("hidden", "");
        let _ = tile.append_child(&avatar);
    }
    if let Some(cap) = part("figcaption", "") {
        if let Some(name) = part("span", "name") {
            let _ = cap.append_child(&name);
        }
        if let Some(muted) = part("span", "muted-mark") {
            let _ = muted.set_attribute("role", "img");
            let _ = muted.set_attribute("hidden", "");
            // The same picture as the own tile's mark.
            if let Some(own) = el(doc, "self-muted") {
                muted.set_inner_html(&own.inner_html());
            }
            let _ = cap.append_child(&muted);
        }
        let _ = tile.append_child(&cap);
    }
    if let Ok(status) = doc.create_element("p") {
        status.set_class_name("tile-status");
        let _ = status.set_attribute("role", "status");
        let _ = tile.append_child(&status);
    }
    if let Ok(retry) = doc.create_element("button") {
        retry.set_class_name("plain retry");
        let _ = retry.set_attribute("type", "button");
        let _ = retry.set_attribute("hidden", "");
        retry.set_text_content(Some(&Text::Retry.get()));
        let _ = tile.append_child(&retry);
    }
    let _ = grid.append_child(&tile);
    app.tiles.borrow_mut().insert(
        sid.to_owned(),
        Tile {
            el: tile,
            attached: false,
            reports: PeerReports::default(),
        },
    );
    // The library is inside its own packet handler now; the canvases go to
    // it once that has returned.
    let a = app.clone();
    spawn_local(async move { refresh_tiles(&a) });
}

/// Hands a tile's canvases to the library. `false` while it is busy or does
/// not know the peer yet; the next refresh tries again.
fn attach(app: &App, client: &VideoCallClient, sid: &str) -> bool {
    let canvas =
        |id: String| el(&app.doc, &id).and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok());
    let (Some(v), Some(s)) = (canvas(format!("v-{sid}")), canvas(format!("s-{sid}"))) else {
        return false;
    };
    client.set_peer_video_canvas(sid, v).is_ok() && client.set_peer_screen_canvas(sid, s).is_ok()
}

fn remove_tile(app: &Rc<App>, sid: &str) {
    if let Some(t) = app.tiles.borrow_mut().remove(sid) {
        t.el.remove();
    }
}

/// Names, camera and screen state of the remote tiles.
fn refresh_tiles(app: &Rc<App>) {
    let media = app.media.borrow();
    let Some(m) = media.as_ref() else { return };
    let model = app.model.borrow();
    for (sid, tile) in app.tiles.borrow_mut().iter_mut() {
        if !tile.attached {
            tile.attached = attach(app, &m.client, sid);
        }
        let name = m
            .client
            .get_peer_user_id(sid)
            .and_then(|u| model.name_of(&u))
            .unwrap_or_default();
        if let Ok(Some(cap)) = tile.el.query_selector("figcaption .name") {
            cap.set_text_content(Some(&name));
        }
        // D 11.5: nothing for a second, then "Waiting for keys", then after
        // ten seconds "Can't decrypt" with Retry.
        let state = match (app.keys.borrow().as_ref(), m.client.get_peer_user_id(sid)) {
            (Some(k), Some(u)) => k.sender_state(u.as_bytes()),
            _ => SenderState::Ok,
        };
        let shown = if name.is_empty() {
            Text::Someone.get().to_owned()
        } else {
            name.clone()
        };
        if let Ok(Some(status)) = tile.el.query_selector(".tile-status") {
            status.set_text_content(Some(&match state {
                SenderState::Ok => String::new(),
                SenderState::WaitingForKeys => Text::WaitingForKeys.get().to_owned(),
                SenderState::CantDecrypt => Text::CantDecrypt.with_name(&shown),
            }));
        }
        if let Ok(Some(retry)) = tile.el.query_selector(".retry") {
            let _ = retry.toggle_attribute_with_force("hidden", state != SenderState::CantDecrypt);
        }
        let screen = m.client.is_screen_share_enabled_for_peer(sid);
        let video = m.client.is_video_enabled_for_peer(sid);
        set_hidden(&app.doc, &format!("s-{sid}"), !screen);
        set_hidden(&app.doc, &format!("v-{sid}"), !video);
        // Initials come from the name alone, without the "(guest)" suffix.
        let person = m
            .client
            .get_peer_user_id(sid)
            .and_then(|u| model.participants.iter().find(|p| p.user == u))
            .map(|p| p.display_name.clone())
            .unwrap_or_default();
        let mic = tile.reports.mic(
            m.client.is_audio_enabled_for_peer(sid),
            model.protection,
            state,
        );
        let seen = tile_state(&person, mic, video, screen);
        if let Ok(Some(avatar)) = tile.el.query_selector(".avatar") {
            avatar.set_text_content(seen.initials.as_deref());
            let _ = avatar.toggle_attribute_with_force("hidden", seen.initials.is_none());
        }
        if let Ok(Some(mark)) = tile.el.query_selector(".muted-mark") {
            let _ = mark.set_attribute("aria-label", &Text::MicMuted.with_name(&shown));
            let _ = mark.toggle_attribute_with_force("hidden", !seen.muted);
        }
    }
    // Re-affirmed so a heartbeat after a reconnect inside the library
    // carries them (upstream's page does the same).
    m.client.set_audio_enabled(model.mic);
    m.client.set_video_enabled(model.camera);
    drop(model);
    drop(media);
    render_e2ee(app);
}

fn start_tick(app: &Rc<App>) {
    if app.tick.get().is_some() {
        return;
    }
    let a = app.clone();
    let c = Closure::<dyn FnMut()>::new(move || refresh_tiles(&a));
    if let Ok(id) = app
        .win
        .set_interval_with_callback_and_timeout_and_arguments_0(c.as_ref().unchecked_ref(), TICK_MS)
    {
        app.tick.set(Some(id));
    }
    app.keep.borrow_mut().push(c);
}

fn stop_tick(app: &Rc<App>) {
    if let Some(id) = app.tick.take() {
        app.win.clear_interval_with_handle(id);
    }
}
