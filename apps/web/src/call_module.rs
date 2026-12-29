//! The real [`CallPort`]: runs a call in the lazily loaded call module (a
//! separate wasm, so the app's own never links the engine). The page's boot
//! script fetches it on the first join (`globalThis.parlaCall.load()`); until
//! then nothing is downloaded and nothing runs.
//!
//! The module speaks HTTP-shaped host callbacks; [`crate::call_bridge`] maps
//! them to the provider's neutral key delivery and the module's state to
//! [`CallReport`]s. Nothing is borrowed across a call into the module, and
//! what a call of an old [`CallId`] says is dropped.
//!
//! Video is a DOM element over the canvas, owned here and removed on leave.
//! The only timers are the module's own, and they run while a call is up.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use domain::{CallKeyDelivery, CallRole, ChatProvider, ConversationId, RelayCallJoin};
use futures::StreamExt as _;
use futures::future::{AbortHandle, Abortable};
use js_sys::{Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};

use crate::call::{CallId, CallPort, CallReport, CallReporter, StageRect};
use crate::call_bridge::{self, Answer, Frame, StateRelay};

/// One running call: everything the port must undo on leave.
struct Active {
    call: CallId,
    conversation: ConversationId,
    relay: Option<Rc<StateRelay>>,
    /// The module's `MemberCall`, once started.
    member: Option<JsValue>,
    /// The last role the session gave after the join, for a module that was
    /// still loading then.
    role: Option<CallRole>,
    stage: Option<web_sys::HtmlElement>,
    events: Option<AbortHandle>,
    resize: Option<Closure<dyn FnMut()>>,
    /// The host callbacks the module holds.
    keep: Vec<Box<dyn Any>>,
    /// The ids the module last drew, for a relayout on resize.
    tiles: Vec<String>,
    /// What assistive technology reads: the stage, and each tile by its id.
    stage_label: String,
    labels: Vec<(String, String)>,
}

#[derive(Default)]
struct Inner {
    reporter: RefCell<Option<CallReporter>>,
    active: RefCell<Option<Active>>,
}

pub struct ModulePort {
    provider: Arc<dyn ChatProvider>,
    inner: Rc<Inner>,
    /// The theme observer, dropped with the port.
    theme_watch: RefCell<Option<gpui::Subscription>>,
}

impl ModulePort {
    pub fn new(provider: Arc<dyn ChatProvider>) -> Self {
        Self {
            provider,
            inner: Rc::default(),
            theme_watch: RefCell::default(),
        }
    }

    /// Keeps a live call's DOM geometry in step with the active theme.
    pub fn follow_theme(&self, cx: &mut gpui::App) {
        let inner = Rc::downgrade(&self.inner);
        let watch = themes::watch_theme(cx, move |_| {
            if let Some(inner) = inner.upgrade() {
                inner.relayout(None);
            }
        });
        *self.theme_watch.borrow_mut() = Some(watch);
    }
}

fn str_js(s: &str) -> JsValue {
    JsValue::from_str(s)
}

fn apply_tile_radius(stage: &web_sys::HtmlElement) {
    // The tile corner comes from the active theme, not from the page's CSS.
    let _ = stage.style().set_property(
        "--call-tile-radius",
        &format!("{}px", f32::from(themes::metrics::radius_lg())),
    );
}

fn call_method(target: &JsValue, name: &str, args: &[JsValue]) -> Option<JsValue> {
    let f: Function = Reflect::get(target, &str_js(name)).ok()?.dyn_into().ok()?;
    let list = js_sys::Array::new();
    for a in args {
        list.push(a);
    }
    f.apply(target, &list).ok()
}

fn tell_role(member: &JsValue, role: CallRole) {
    call_method(member, "setRole", &[str_js(call_bridge::role_name(role))]);
}

fn answer_js(a: Answer) -> JsValue {
    let o = Object::new();
    let _ = Reflect::set(
        &o,
        &str_js("status"),
        &JsValue::from_f64(f64::from(a.status)),
    );
    let _ = Reflect::set(&o, &str_js("body"), &str_js(&a.body));
    o.into()
}

/// Whether the page has what a call needs.
fn supported(win: &web_sys::Window) -> bool {
    let has = |t: &JsValue, k: &str| Reflect::has(t, &str_js(k)).unwrap_or(false);
    let w: &JsValue = win.as_ref();
    has(w, "WebAssembly")
        && (has(w, "AudioContext") || has(w, "webkitAudioContext"))
        && has(win.navigator().as_ref(), "mediaDevices")
}

impl Inner {
    /// Is `call` the one still wanted?
    fn current(&self, call: CallId) -> bool {
        self.active
            .borrow()
            .as_ref()
            .is_some_and(|a| a.call == call)
    }

    fn post(&self, call: CallId, report: CallReport) {
        let reporter = self.reporter.borrow().clone();
        if let Some(r) = reporter {
            r.post(call, report);
        }
    }

    /// Ends the call's browser side: the module, the forwarder, the stage.
    fn teardown(&self) -> Option<ConversationId> {
        // Taken out first: nothing stays borrowed while the module runs.
        let a = self.active.borrow_mut().take()?;
        if let Some(r) = &a.relay {
            r.close();
        }
        if let Some(h) = &a.events {
            h.abort();
        }
        if let (Some(w), Some(f)) = (web_sys::window(), &a.resize) {
            let _ = w.remove_event_listener_with_callback("resize", f.as_ref().unchecked_ref());
        }
        if let Some(m) = &a.member {
            call_method(m, "leave", &[]);
        }
        if let Some(s) = &a.stage {
            s.remove();
        }
        Some(a.conversation)
    }

    /// Lays the tiles out in the stage.
    fn relayout(&self, ids: Option<Vec<String>>) {
        let stage = self.active.borrow().as_ref().and_then(|a| a.stage.clone());
        if let Some(stage) = stage {
            apply_tile_radius(&stage);
        }
        let (member, stage, ids) = {
            let mut g = self.active.borrow_mut();
            let Some(a) = g.as_mut() else { return };
            if let Some(ids) = ids {
                a.tiles = ids;
            }
            (a.member.clone(), a.stage.clone(), a.tiles.clone())
        };
        let (Some(member), Some(stage)) = (member, stage) else {
            return;
        };
        // An empty stage, or one the app has not placed yet, stays hidden.
        let _ = stage.set_attribute("data-tiles", &ids.len().to_string());
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let json = call_bridge::layout_json(
            &refs,
            f64::from(stage.client_width()),
            f64::from(stage.client_height()),
            f64::from(f32::from(themes::metrics::SPACE_4)),
            f64::from(f32::from(themes::metrics::LAYOUT_VIDEO_TILE_WIDTH)),
        );
        call_method(&member, "layout", &[str_js(&json)]);
        self.apply_labels();
    }

    /// The app reserved `rect` (window pixels) for the video, or took it back.
    fn place(&self, rect: Option<StageRect>) {
        let stage = {
            let g = self.active.borrow();
            let Some(a) = g.as_ref() else { return };
            a.stage.clone()
        };
        let Some(stage) = stage else { return };
        let style = stage.style();
        match rect {
            Some(r) => {
                for (k, v) in [
                    ("--call-stage-x", r.x),
                    ("--call-stage-y", r.y),
                    ("--call-stage-w", r.width),
                    ("--call-stage-h", r.height),
                ] {
                    let _ = style.set_property(k, &format!("{v}px"));
                }
                let _ = stage.set_attribute("data-placed", "");
            }
            None => {
                let _ = stage.remove_attribute("data-placed");
            }
        }
        self.relayout(None);
    }

    fn describe(&self, stage_label: &str, tiles: &[(String, String)]) {
        if let Some(a) = self.active.borrow_mut().as_mut() {
            a.stage_label = stage_label.to_owned();
            a.labels = tiles.to_vec();
        }
        self.apply_labels();
    }

    /// Names the stage and each video for assistive technology: the module's
    /// own elements (`...-self` and `...-v-<id>`), found by their ids.
    fn apply_labels(&self) {
        let (stage, label, labels) = {
            let g = self.active.borrow();
            let Some(a) = g.as_ref() else { return };
            let Some(stage) = a.stage.clone() else { return };
            (stage, a.stage_label.clone(), a.labels.clone())
        };
        if !label.is_empty() {
            let _ = stage.set_attribute("aria-label", &label);
        }
        let Ok(found) = stage.query_selector_all("canvas, video") else {
            return;
        };
        for i in 0..found.length() {
            let Some(el) = found
                .item(i)
                .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
            else {
                continue;
            };
            let id = el.id();
            let name = labels.iter().find(|(tile, _)| tile_element_id(&id, tile));
            if let Some((_, name)) = name {
                let _ = el.set_attribute("role", "img");
                let _ = el.set_attribute("aria-label", name);
            }
        }
    }
}

impl CallPort for ModulePort {
    fn bind(&self, reporter: CallReporter) {
        *self.inner.reporter.borrow_mut() = Some(reporter);
    }

    fn join(&self, conversation: &ConversationId, join: RelayCallJoin, call: CallId) {
        // A call still held is let go: one call at a time.
        self.inner.teardown();
        *self.inner.active.borrow_mut() = Some(Active {
            call,
            conversation: conversation.clone(),
            relay: None,
            member: None,
            role: None,
            stage: None,
            events: None,
            resize: None,
            keep: Vec::new(),
            tiles: Vec::new(),
            stage_label: String::new(),
            labels: Vec::new(),
        });
        let inner = self.inner.clone();
        let provider = self.provider.clone();
        let conversation = conversation.clone();
        spawn_local(async move {
            match start(&inner, provider, conversation, join, call).await {
                Ok(()) => {}
                Err(Fail::Unavailable) => {
                    if inner.current(call) {
                        inner.teardown();
                        inner.post(call, CallReport::Unavailable);
                    }
                }
                Err(Fail::Broken(why)) => {
                    if inner.current(call) {
                        inner.teardown();
                        inner.post(call, CallReport::Failed(why));
                    }
                }
            }
        });
    }

    fn leave(&self, _conversation: &ConversationId) {
        self.inner.teardown();
    }

    fn set_mic(&self, on: bool) {
        let member = self
            .inner
            .active
            .borrow()
            .as_ref()
            .and_then(|a| a.member.clone());
        if let Some(m) = member {
            call_method(&m, "setMic", &[JsValue::from_bool(on)]);
        }
    }

    fn set_camera(&self, on: bool) {
        let member = self
            .inner
            .active
            .borrow()
            .as_ref()
            .and_then(|a| a.member.clone());
        if let Some(m) = member {
            call_method(&m, "setCamera", &[JsValue::from_bool(on)]);
        }
    }

    fn set_role(&self, role: CallRole) {
        let member = {
            let mut g = self.inner.active.borrow_mut();
            let Some(a) = g.as_mut() else { return };
            a.role = Some(role);
            a.member.clone()
        };
        if let Some(m) = member {
            tell_role(&m, role);
        }
    }

    fn place_stage(&self, rect: Option<StageRect>) {
        self.inner.place(rect);
    }

    fn describe_stage(&self, stage: &str, tiles: &[(String, String)]) {
        self.inner.describe(stage, tiles);
    }
}

/// A host notification: nothing is answered.
type PlainHook = Closure<dyn FnMut(JsValue)>;

enum Fail {
    /// The module cannot run here: the ladder's next rung.
    Unavailable,
    Broken(String),
}

/// Loads the module through the boot script's loader.
async fn load_module() -> Result<JsValue, Fail> {
    let win = web_sys::window().ok_or(Fail::Unavailable)?;
    if !supported(&win) {
        return Err(Fail::Unavailable);
    }
    let loader = Reflect::get(win.as_ref(), &str_js("parlaCall"))
        .ok()
        .filter(|v| v.is_object())
        .ok_or(Fail::Unavailable)?;
    let promise = call_method(&loader, "load", &[]).ok_or(Fail::Unavailable)?;
    JsFuture::from(Promise::resolve(&promise))
        .await
        .map_err(|_| Fail::Unavailable)
}

async fn start(
    inner: &Rc<Inner>,
    provider: Arc<dyn ChatProvider>,
    conversation: ConversationId,
    join: RelayCallJoin,
    call: CallId,
) -> Result<(), Fail> {
    let Some(cfg_json) = call_bridge::module_config(&join) else {
        return Err(Fail::Broken("the join has no end-to-end encryption".into()));
    };
    let glue = load_module().await?;
    // Left while the module was loading.
    if !inner.current(call) {
        return Ok(());
    }
    let win = web_sys::window().ok_or(Fail::Unavailable)?;
    let doc = win.document().ok_or(Fail::Unavailable)?;
    let body = doc.body().ok_or(Fail::Unavailable)?;
    let stage: web_sys::HtmlElement = doc
        .create_element("div")
        .map_err(|_| Fail::Unavailable)?
        .dyn_into()
        .map_err(|_| Fail::Unavailable)?;
    stage.set_class_name("call-stage");
    let _ = stage.set_attribute("data-tiles", "0");
    let _ = stage.set_attribute("role", "group");
    apply_tile_radius(&stage);
    body.append_child(&stage).map_err(|_| Fail::Unavailable)?;
    if let Some(a) = inner.active.borrow_mut().as_mut() {
        a.stage = Some(stage.clone());
    }

    let e2ee = join.e2ee.as_ref().ok_or(Fail::Unavailable)?;
    let delivery: Arc<dyn CallKeyDelivery> = e2ee.delivery.clone();
    // Taken before the module starts so no key event is missed.
    let events = delivery.events();

    let relay = {
        let inner = inner.clone();
        Rc::new(StateRelay::new(
            call,
            Box::new(move |c, r| inner.post(c, r)),
        ))
    };
    let mut keep: Vec<Box<dyn Any>> = Vec::new();
    let host = Object::new();
    let mut add = |name: &str, f: Closure<dyn FnMut(JsValue) -> Promise>| {
        let _ = Reflect::set(&host, &str_js(name), f.as_ref());
        keep.push(Box::new(f));
    };

    add("claimGroup", {
        let d = delivery.clone();
        Closure::new(move |arg: JsValue| {
            let d = d.clone();
            let claim = arg.as_string().and_then(|b| call_bridge::parse_claim(&b));
            future_to_promise(async move {
                Ok(answer_js(match claim {
                    Some((group, replaces)) => {
                        call_bridge::claim_answer(d.create_group(group, replaces).await)
                    }
                    None => Answer {
                        status: 400,
                        body: String::new(),
                    },
                }))
            })
        })
    });
    add("sendKeyPackage", {
        let d = delivery.clone();
        Closure::new(move |arg: JsValue| {
            let d = d.clone();
            let kp = arg
                .as_string()
                .and_then(|b| call_bridge::parse_key_package(&b));
            future_to_promise(async move {
                Ok(answer_js(match kp {
                    Some(kp) => call_bridge::key_package_answer(d.send_key_package(kp).await),
                    None => Answer {
                        status: 400,
                        body: String::new(),
                    },
                }))
            })
        })
    });
    add("sendCommit", {
        let d = delivery.clone();
        Closure::new(move |arg: JsValue| {
            let d = d.clone();
            let commit = arg.as_string().and_then(|b| call_bridge::parse_commit(&b));
            future_to_promise(async move {
                Ok(answer_js(match commit {
                    Some(c) => call_bridge::commit_answer(d.send_commit(c).await),
                    None => Answer {
                        status: 400,
                        body: String::new(),
                    },
                }))
            })
        })
    });
    add("commitsAfter", {
        let d = delivery.clone();
        Closure::new(move |arg: JsValue| {
            let d = d.clone();
            let after = arg.as_f64().unwrap_or(0.0).max(0.0) as u64;
            future_to_promise(async move {
                Ok(answer_js(call_bridge::commits_answer(
                    d.commits_after(after).await,
                )))
            })
        })
    });
    add("audience", {
        let d = delivery.clone();
        Closure::new(move |_| {
            let d = d.clone();
            future_to_promise(async move {
                Ok(answer_js(call_bridge::audience_answer(d.audience().await)))
            })
        })
    });
    add("rejoin", {
        let provider = provider.clone();
        let conversation = conversation.clone();
        let inner = inner.clone();
        Closure::new(move |_| {
            let provider = provider.clone();
            let conversation = conversation.clone();
            let inner = inner.clone();
            future_to_promise(async move {
                if !inner.current(call) {
                    return Ok(JsValue::NULL);
                }
                match provider.relay_call_join(&conversation).await {
                    Ok(j) => {
                        // The role may have changed while the socket was down.
                        if let Some(role) = j.e2ee.as_ref().and_then(|e| e.webinar) {
                            inner.post(call, CallReport::Role(role));
                        }
                        Ok(
                            js_sys::JSON::parse(&call_bridge::rejoin_body(&j).to_string())
                                .unwrap_or(JsValue::NULL),
                        )
                    }
                    Err(_) => Ok(JsValue::NULL),
                }
            })
        })
    });
    let mut plain: Vec<(&str, PlainHook)> = Vec::new();
    plain.push((
        "onState",
        Closure::new({
            let relay = relay.clone();
            let inner = inner.clone();
            move |json: JsValue| {
                let Some(json) = json.as_string() else { return };
                if let Some(state) = relay.on_state(&json) {
                    let ids: Vec<String> =
                        state.video_ids().into_iter().map(str::to_owned).collect();
                    inner.post(call, CallReport::Video(state.video_tiles()));
                    // After this call returns: the module is not re-entered
                    // from inside its own notification.
                    let inner = inner.clone();
                    spawn_local(async move { inner.relayout(Some(ids)) });
                }
            }
        }),
    ));
    plain.push((
        "setMedia",
        Closure::new({
            let relay = relay.clone();
            move |o: JsValue| {
                let flag = |k: &str| {
                    Reflect::get(&o, &str_js(k))
                        .ok()
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                };
                relay.on_media(flag("mic"), flag("camera"));
            }
        }),
    ));
    for (name, f) in plain {
        let _ = Reflect::set(&host, &str_js(name), f.as_ref());
        keep.push(Box::new(f));
    }

    // The config: the join's JSON, the device key as bytes (zeroed by the
    // module once copied) and the stage.
    let cfg = js_sys::JSON::parse(&cfg_json.to_string()).map_err(|_| Fail::Unavailable)?;
    // Looked up before the key is copied: no exit path leaves it unzeroed.
    let start_fn: Function = Reflect::get(&glue, &str_js("memberStart"))
        .ok()
        .and_then(|f| f.dyn_into().ok())
        .ok_or(Fail::Unavailable)?;
    let key = Uint8Array::new_with_length(32);
    key.copy_from(&e2ee.device_key[..]);
    let _ = Reflect::set(&cfg, &str_js("deviceKey"), &key);
    let _ = Reflect::set(&cfg, &str_js("mount"), &stage);

    let started = start_fn.call2(&JsValue::UNDEFINED, &cfg, &host);
    // Zeroed whether or not the module started.
    key.fill(0, 0, 32);
    let member = started.map_err(|_| Fail::Broken("the call module refused to start".into()))?;

    // Key events reach the module until the call ends.
    let (handle, registration) = AbortHandle::new_pair();
    {
        let member = member.clone();
        let call_id = call;
        let call_name = join.call_id.to_string();
        let inner = inner.clone();
        spawn_local(async move {
            let _ = Abortable::new(
                async move {
                    let mut events = events;
                    while let Some(ev) = events.next().await {
                        if !inner.current(call_id) {
                            break;
                        }
                        match call_bridge::event_frame(&call_name, &ev) {
                            Frame::Roster(j) => call_method(&member, "roster", &[str_js(&j)]),
                            Frame::KeyPackage(j) => {
                                call_method(&member, "keyPackage", &[str_js(&j)])
                            }
                            Frame::Commit(j) => call_method(&member, "commit", &[str_js(&j)]),
                            Frame::Welcome(j) => call_method(&member, "welcome", &[str_js(&j)]),
                            Frame::GroupReset(j) => {
                                call_method(&member, "groupReset", &[str_js(&j)])
                            }
                            Frame::Resync => call_method(&member, "resync", &[]),
                            Frame::Audience => call_method(&member, "audienceChanged", &[]),
                        };
                    }
                },
                registration,
            )
            .await;
        });
    }

    // The stage follows the window: an event, not a timer.
    let resize = Closure::<dyn FnMut()>::new({
        let inner = inner.clone();
        move || inner.relayout(None)
    });
    let _ = win.add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref());

    let mut g = inner.active.borrow_mut();
    match g.as_mut() {
        Some(a) if a.call == call => {
            a.relay = Some(relay);
            a.member = Some(member.clone());
            a.events = Some(handle);
            a.resize = Some(resize);
            a.keep = keep;
            let role = a.role;
            // Released first: the module may call back into the port.
            drop(g);
            if let Some(role) = role {
                tell_role(&member, role);
            }
            Ok(())
        }
        _ => {
            // Left during the start: undo what was just made.
            drop(g);
            relay.close();
            handle.abort();
            let _ =
                win.remove_event_listener_with_callback("resize", resize.as_ref().unchecked_ref());
            call_method(&member, "leave", &[]);
            stage.remove();
            Ok(())
        }
    }
}

/// Whether `id` is the id the module gave the element of `tile`:
/// `parla-call-<seq>-self` or `parla-call-<seq>-v-<tile>`, exactly.
fn tile_element_id(id: &str, tile: &str) -> bool {
    let Some(rest) = id.strip_prefix("parla-call-") else {
        return false;
    };
    let Some((seq, tail)) = rest.split_once('-') else {
        return false;
    };
    if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if tile == "self" {
        tail == "self"
    } else {
        tail.strip_prefix("v-") == Some(tile)
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use domain::UserId;
    use domain::test_support::FakeProvider;
    use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

    wasm_bindgen_test_configure!(run_in_browser);

    fn live_call(stage: web_sys::HtmlElement) -> Active {
        Active {
            call: CallId::new(1),
            conversation: ConversationId("C1".into()),
            relay: None,
            member: None,
            role: None,
            stage: Some(stage),
            events: None,
            resize: None,
            keep: Vec::new(),
            tiles: Vec::new(),
            stage_label: String::new(),
            labels: Vec::new(),
        }
    }

    /// A theme applied during a call reaches the tiles through the port's own
    /// observer: nothing here lays the stage out.
    #[wasm_bindgen_test]
    async fn a_theme_change_during_a_call_reaches_the_tile_radius() {
        let stage: web_sys::HtmlElement = web_sys::window()
            .unwrap()
            .document()
            .unwrap()
            .create_element("div")
            .unwrap()
            .dyn_into()
            .unwrap();
        let (done, radius) = futures::channel::oneshot::channel();
        gpui_platform::single_threaded_web().run(move |cx| {
            themes::init(cx, &settings::Settings::default());
            let provider = FakeProvider::new("w1", UserId("u1".into()));
            let port = ModulePort::new(Arc::new(provider));
            *port.inner.active.borrow_mut() = Some(live_call(stage.clone()));
            port.follow_theme(cx);
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    let family = br#"{ "name": "Round", "themes": [ { "name": "Round",
                        "appearance": "dark", "style": { "radius.lg": 23 } } ] }"#;
                    let registry = themes::ThemeRegistry::global(cx);
                    themes::load_user_family(&registry, family).unwrap();
                    let mut settings = settings::Settings::default();
                    settings.theme.mode = settings::ThemeMode::Dark;
                    settings.theme.dark = "Round".into();
                    themes::apply(cx, &settings);
                });
                let got = stage.style().get_property_value("--call-tile-radius");
                drop(port);
                let _ = done.send(got.unwrap());
            })
            .detach();
        });
        assert_eq!(radius.await.expect("the app did not launch"), "23px");
    }
}
