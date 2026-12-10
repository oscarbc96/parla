//! The browser side: runs the diff core's operations against the page and
//! turns DOM clicks into AccessKit actions. Thin on purpose; the logic is in
//! [`crate::Mirror`] and tested on the host.
//!
//! The page's Content-Security-Policy has `style-src 'self'`, so every style
//! is set through the CSS object model (`cssText`, `setProperty`), never
//! through a `<style>` element or a `style` attribute.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use accesskit::{Action, ActionRequest, NodeId, TreeId, TreeUpdate};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, Element, HtmlElement};

use crate::backend::{Backend, Table, apply};
use crate::mirror::Mirror;
use crate::view::{Id, Rect, Tag};

/// Attribute that maps a mirror element back to its AccessKit node.
const ID_ATTR: &str = "data-a11y-id";
/// Matches a mirror element (a constant, so a lookup allocates nothing).
const ID_SELECTOR: &str = "[data-a11y-id]";
/// Matches an element a screen reader skips.
const HIDDEN_SELECTOR: &str = "[aria-hidden=\"true\"]";

/// What the bridge needs from GPUI.
pub struct Callbacks {
    /// Tells GPUI a screen reader is here: it starts building the tree.
    pub activate: Box<dyn Fn()>,
    /// Sends an action to GPUI.
    pub action: Box<dyn Fn(ActionRequest)>,
}

const NODE_STYLE: &str = "position:absolute;margin:0;padding:0;border:0;overflow:visible;\
    color:transparent;background:none;pointer-events:none;font:12px/1 sans-serif;\
    white-space:nowrap;box-sizing:border-box;";
const HOST_STYLE: &str = "position:fixed;inset:0;overflow:hidden;pointer-events:none;";
// Visually hidden, still read: the usual clip recipe (not display:none).
const HIDDEN_STYLE: &str = "position:absolute;width:1px;height:1px;margin:-1px;padding:0;\
    border:0;overflow:hidden;clip-path:inset(50%);white-space:nowrap;";
// The button is hidden until the keyboard reaches it. System colours only.
const BUTTON_HIDDEN: &str = "position:fixed;left:0;top:0;width:1px;height:1px;overflow:hidden;\
    clip-path:inset(50%);padding:0;border:0;white-space:nowrap;pointer-events:auto;";
const BUTTON_SHOWN: &str = "position:fixed;left:8px;top:8px;z-index:2147483647;padding:8px 12px;\
    background:Canvas;color:CanvasText;border:2px solid Highlight;border-radius:4px;\
    font:16px system-ui,sans-serif;pointer-events:auto;cursor:pointer;";

struct DomBackend {
    document: Document,
    host: HtmlElement,
    table: Table<HtmlElement>,
    polite: HtmlElement,
    assertive: HtmlElement,
    /// The page's hidden text input: it keeps DOM focus while a text field is
    /// focused, and it is what a screen reader reads for that field.
    input: HtmlElement,
    /// Gives DOM focus back to the text input (blur, then focus).
    refocus: Rc<dyn Fn()>,
    /// What the text input is called when the tree gives no name and the page
    /// has no title.
    input_label: String,
    /// A touch device: blurring the text input would close the soft keyboard.
    touch: bool,
    /// True while the bridge itself moves DOM focus, so the `focusin` that
    /// causes is not reported back to GPUI as the user's move.
    syncing: Rc<Cell<bool>>,
    /// A move of the page's elements dropped DOM focus and it could not be put
    /// back on the same element: the mirror computes its focus again.
    lost: bool,
}

impl DomBackend {
    fn el(&self, id: Id) -> Option<&HtmlElement> {
        self.table.get(id)
    }

    /// Whether DOM focus is on a mirror element, or on nothing (a removed
    /// element drops it to the body).
    fn focus_is_lost_or_mirrored(&self) -> bool {
        match self.document.active_element() {
            None => true,
            Some(active) => {
                active.tag_name().eq_ignore_ascii_case("body")
                    || self.host.contains(Some(active.as_ref()))
            }
        }
    }

    /// Whether the bridge may move DOM focus: it is on nothing, on the mirror
    /// or on the text input, not on an input the page owns.
    fn focus_is_ours(&self) -> bool {
        self.focus_is_lost_or_mirrored()
            || self.document.active_element().as_ref() == Some(self.input.as_ref())
    }

    /// Runs `change` on the page's elements, which moves or detaches `node`
    /// and what is under it. The browser drops DOM focus when the focused
    /// element is moved, so the element that held it is focused again after
    /// (the text input when it cannot be). The focus events this causes are
    /// not the user's.
    fn keeping_focus(&mut self, node: &web_sys::Node, change: impl FnOnce()) {
        let held = self
            .document
            .active_element()
            .filter(|a| node.contains(Some(a.as_ref())));
        self.syncing.set(true);
        change();
        self.syncing.set(false);
        let Some(held) = held.and_then(|a| a.dyn_into::<HtmlElement>().ok()) else {
            return;
        };
        if self.document.active_element().as_ref() == Some(held.as_ref()) {
            return;
        }
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        self.syncing.set(true);
        let _ = held.focus_with_options(&options);
        self.syncing.set(false);
        if self.document.active_element().as_ref() != Some(held.as_ref()) {
            if self.focus_is_lost_or_mirrored() {
                self.give_back_focus();
            }
            self.lost = true;
        }
    }

    fn give_back_focus(&self) {
        self.syncing.set(true);
        (self.refocus)();
        self.syncing.set(false);
    }

    /// The text input's name when the tree gives none: the page's title, else
    /// the localized fallback (a focused control always has a name).
    fn default_name(&self) -> String {
        let title = self.document.title();
        if title.trim().is_empty() {
            self.input_label.clone()
        } else {
            title
        }
    }
}

impl Backend for DomBackend {
    fn root(&mut self, id: Id) {
        if let Some(el) = self.el(id) {
            let _ = self.host.append_child(el);
        }
    }

    fn create(&mut self, id: Id, tag: Tag) {
        let Some(el) = self
            .document
            .create_element(tag.name())
            .ok()
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            return;
        };
        let _ = el.set_attribute(ID_ATTR, &id.to_string());
        el.style().set_css_text(NODE_STYLE);
        if let Some(old) = self.table.insert(id, el.clone()) {
            // Same id, new tag: the new element takes the old one's place.
            self.keeping_focus(old.as_ref(), || {
                while let Some(child) = old.first_child() {
                    let _ = el.append_child(&child);
                }
                let _ = old.replace_with_with_node_1(&el);
            });
        }
    }

    fn role(&mut self, id: Id, role: Option<&'static str>) {
        if let Some(el) = self.el(id) {
            match role {
                Some(r) => drop(el.set_attribute("role", r)),
                None => drop(el.remove_attribute("role")),
            }
        }
    }

    fn attr(&mut self, id: Id, name: &'static str, value: Option<&str>) {
        if let Some(el) = self.el(id) {
            match value {
                Some(v) => drop(el.set_attribute(name, v)),
                None => drop(el.remove_attribute(name)),
            }
        }
    }

    fn text(&mut self, id: Id, text: Option<&str>) {
        if let Some(el) = self.el(id) {
            el.set_text_content(text);
        }
    }

    fn rect(&mut self, id: Id, rect: Option<Rect>) {
        if let Some(el) = self.el(id) {
            let style = el.style();
            let Some(rect) = rect else {
                for name in ["left", "top", "width", "height"] {
                    let _ = style.remove_property(name);
                }
                return;
            };
            let px = |v: i32| format!("{v}px");
            let _ = style.set_property("left", &px(rect.x));
            let _ = style.set_property("top", &px(rect.y));
            let _ = style.set_property("width", &px(rect.w));
            let _ = style.set_property("height", &px(rect.h));
        }
    }

    fn children(&mut self, id: Id, children: &[Id]) {
        let Some(parent) = self.el(id).cloned() else {
            return;
        };
        let gone = self.table.set_children(id, children);
        let wanted: Vec<Option<HtmlElement>> =
            children.iter().map(|c| self.el(*c).cloned()).collect();
        let gone: Vec<HtmlElement> = gone
            .into_iter()
            .filter_map(|g| self.el(g).cloned())
            .collect();
        self.keeping_focus(parent.as_ref(), || {
            for c in &gone {
                if c.parent_node().as_ref() == Some(parent.as_ref()) {
                    let _ = parent.remove_child(c);
                }
            }
            // Walk the wanted order against what is there: leave what is in
            // place, insert (or move) what is not, drop the strays.
            let mut cursor = parent.first_child();
            for el in wanted.iter().flatten() {
                let node: &web_sys::Node = el.as_ref();
                if cursor.as_ref() == Some(node) {
                    cursor = node.next_sibling();
                } else {
                    let _ = parent.insert_before(node, cursor.as_ref());
                }
            }
            while let Some(stray) = cursor {
                cursor = stray.next_sibling();
                let _ = parent.remove_child(&stray);
            }
        });
    }

    fn remove(&mut self, id: Id) {
        let held_focus = self.el(id).is_some_and(|el| {
            self.document
                .active_element()
                .is_some_and(|a| el.contains(Some(a.as_ref())))
        });
        if let Some(el) = self.el(id) {
            // The removal can fire a focusout: it is not the user's move.
            self.syncing.set(true);
            el.remove();
            self.syncing.set(false);
        }
        self.table.remove_subtree(id);
        if held_focus {
            // The browser drops focus to the body; keys would go nowhere.
            self.give_back_focus();
        }
    }

    fn focus(&mut self, id: Option<Id>) -> bool {
        let Some(id) = id else {
            if self.focus_is_lost_or_mirrored() {
                self.give_back_focus();
            }
            return true;
        };
        let el = self.el(id).cloned();
        // No element, or one a screen reader skips: the text input keeps the
        // keyboard and the core is told.
        let Some(el) = el.filter(|el| !matches!(el.closest(HIDDEN_SELECTOR), Ok(Some(_)))) else {
            if self.focus_is_lost_or_mirrored() {
                self.give_back_focus();
            }
            return false;
        };
        if self.document.active_element().as_ref() == Some(el.as_ref()) {
            return true;
        }
        // Focus is in an input the page owns: the user is typing there.
        if !self.focus_is_ours() {
            return true;
        }
        if !el.has_attribute("tabindex") {
            let _ = el.set_attribute("tabindex", "-1");
        }
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        self.syncing.set(true);
        let _ = el.focus_with_options(&options);
        self.syncing.set(false);
        if self.document.active_element().as_ref() == Some(el.as_ref()) {
            return true;
        }
        // The browser would not focus it (detached, not rendered).
        if self.focus_is_lost_or_mirrored() {
            self.give_back_focus();
        }
        false
    }

    fn refocus(&mut self) {
        // On a touch device the blur would close the soft keyboard.
        if !self.touch {
            self.give_back_focus();
        }
    }

    fn input(
        &mut self,
        name: &str,
        placeholder: Option<&str>,
        multiline: bool,
        extra: &[(&'static str, String)],
    ) {
        let fallback;
        let name = if name.is_empty() {
            fallback = self.default_name();
            fallback.as_str()
        } else {
            name
        };
        let _ = self.input.set_attribute("aria-label", name);
        match placeholder {
            Some(p) => drop(self.input.set_attribute("aria-placeholder", p)),
            None => drop(self.input.remove_attribute("aria-placeholder")),
        }
        let _ = self
            .input
            .set_attribute("aria-multiline", if multiline { "true" } else { "false" });
        for name in crate::INPUT_ATTRS {
            match extra.iter().find(|(n, _)| *n == name) {
                Some((_, v)) => drop(self.input.set_attribute(name, v)),
                None => drop(self.input.remove_attribute(name)),
            }
        }
    }

    fn announce(&mut self, assertive: bool, text: &str) {
        let region = if assertive {
            &self.assertive
        } else {
            &self.polite
        };
        // A new text node each time: the screen reader sees a change even
        // when the words repeat.
        region.set_text_content(Some(text));
    }
}

/// The mirror element an element is (or is under).
fn mirror_of(target: &Element) -> Option<Element> {
    target.closest(ID_SELECTOR).ok().flatten()
}

/// Whether `el` is a mirror element, or under one.
pub fn in_mirror(el: &Element) -> bool {
    mirror_of(el).is_some()
}

/// The node id of the mirror element an event is on (or under).
fn mirror_id(event: &web_sys::Event) -> Option<u64> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    mirror_of(&target)?.get_attribute(ID_ATTR)?.parse().ok()
}

/// Where a key the page sees came from, when it is for GPUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// The hidden text input.
    Input,
    /// An element of the accessibility mirror (a screen reader's focus is on it).
    Mirror,
}

/// Decides, for a key event that reached the body, whether it is for GPUI:
/// from the hidden `input`, or from a mirror element; a key in any other
/// element (a page input that is not ours) is ignored. Checks the input first,
/// so the common typing case never searches the mirror. A key GPUI acts on
/// (Enter, Space) is kept from the page's own handling on a mirror element.
pub fn route_key(event: &web_sys::Event, input: &web_sys::EventTarget) -> Option<KeySource> {
    let target = event.target()?;
    if &target == input {
        return Some(KeySource::Input);
    }
    if !in_mirror(target.dyn_ref::<Element>()?) {
        return None;
    }
    if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>()
        && matches!(key.key().as_str(), "Enter" | " ")
    {
        // GPUI activates on the key; the page must not also scroll or turn
        // it into a click on the mirror element.
        event.prevent_default();
    }
    Some(KeySource::Mirror)
}

type Listener = Closure<dyn FnMut(web_sys::Event)>;

struct Inner {
    mirror: RefCell<Mirror>,
    backend: RefCell<DomBackend>,
    active: Cell<bool>,
    callbacks: Callbacks,
    button: RefCell<Option<HtmlElement>>,
    closures: RefCell<Vec<Listener>>,
    on_enabled: Rc<dyn Fn()>,
    syncing: Rc<Cell<bool>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // A closed window takes its mirror and button out of the page.
        self.backend.borrow().host.remove();
        if let Some(button) = self.button.borrow_mut().take() {
            button.remove();
        }
    }
}

/// The mirror in the page. Cheap to clone. The page's listeners hold it only
/// weakly: when the window drops its last handle the bridge is freed.
#[derive(Clone)]
pub struct WebA11y {
    inner: Rc<Inner>,
}

impl WebA11y {
    /// Puts the "Enable accessibility" button and the mirror root into
    /// `container` (before everything else in it; the page passes `body`, so
    /// they come before the canvas and the text input in reading order). With a remembered choice the
    /// bridge starts on and there is no button. `input` is the page's hidden
    /// text input, which the bridge names. `refocus` gives the keyboard back
    /// to it: it runs after the button is pressed and whenever the tree's
    /// focus leaves a control. `touch`: a touch device, where the text input is
    /// never blurred (that would close the soft keyboard).
    pub fn new(
        document: &Document,
        container: &HtmlElement,
        input: &HtmlElement,
        touch: bool,
        callbacks: Callbacks,
        refocus: Box<dyn Fn()>,
    ) -> Result<Self, wasm_bindgen::JsValue> {
        let refocus: Rc<dyn Fn()> = Rc::from(refocus);
        let syncing = Rc::new(Cell::new(false));
        let config = crate::config::current();
        let make = |style: &str| -> Result<HtmlElement, wasm_bindgen::JsValue> {
            let el: HtmlElement = document.create_element("div")?.dyn_into()?;
            el.style().set_css_text(style);
            Ok(el)
        };
        let host = make(HOST_STYLE)?;
        let polite = make(HIDDEN_STYLE)?;
        let assertive = make(HIDDEN_STYLE)?;
        for (region, mode) in [(&polite, "polite"), (&assertive, "assertive")] {
            region.set_attribute("aria-live", mode)?;
            region.set_attribute("aria-atomic", "true")?;
            host.append_child(region)?;
        }
        container.insert_before(&host, container.first_child().as_ref())?;
        let this = Self {
            inner: Rc::new(Inner {
                mirror: RefCell::new(Mirror::new()),
                backend: RefCell::new(DomBackend {
                    document: document.clone(),
                    host: host.clone(),
                    table: Table::new(),
                    polite,
                    assertive,
                    input: input.clone(),
                    refocus: refocus.clone(),
                    input_label: config.input_label.clone(),
                    touch,
                    syncing: syncing.clone(),
                    lost: false,
                }),
                active: Cell::new(false),
                callbacks,
                button: RefCell::new(None),
                closures: RefCell::new(Vec::new()),
                on_enabled: refocus,
                syncing,
            }),
        };
        // The text input has a name from the start, bridge on or not.
        {
            let backend = this.inner.backend.borrow();
            let _ = input.set_attribute("aria-label", &backend.default_name());
        }
        this.listen_clicks(&host)?;
        this.listen_focus(&host)?;
        if config.remembered {
            this.activate();
        } else {
            this.add_button(document, container, &config)?;
        }
        Ok(this)
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.inner)
    }

    fn strong(weak: &Weak<Inner>) -> Option<Self> {
        weak.upgrade().map(|inner| Self { inner })
    }

    fn keep(
        &self,
        target: &web_sys::EventTarget,
        event: &str,
        f: impl FnMut(web_sys::Event) + 'static,
    ) -> Result<(), wasm_bindgen::JsValue> {
        let closure = Closure::<dyn FnMut(web_sys::Event)>::new(f);
        target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref())?;
        self.inner.closures.borrow_mut().push(closure);
        Ok(())
    }

    /// One click listener on the root: the target's nearest mirror element
    /// says which node was activated.
    fn listen_clicks(&self, host: &HtmlElement) -> Result<(), wasm_bindgen::JsValue> {
        let weak = self.weak();
        self.keep(host, "click", move |event| {
            let Some(this) = Self::strong(&weak) else {
                return;
            };
            let Some(id) = mirror_id(&event) else {
                return;
            };
            (this.inner.callbacks.action)(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(id),
                data: None,
            });
        })
    }

    /// `focusin` and `focusout` listeners on the root. A mirror element that
    /// took DOM focus from the user (a screen reader moving its cursor onto
    /// it) moves GPUI's focus there; on a text field the keyboard goes
    /// straight on to the hidden text input, which speaks for it. DOM focus
    /// leaving the mirror by a move the bridge did not make (a press on the
    /// canvas) makes the next frame set it again. The bridge's own focus moves
    /// are not reported.
    fn listen_focus(&self, host: &HtmlElement) -> Result<(), wasm_bindgen::JsValue> {
        let weak = self.weak();
        self.keep(host, "focusin", move |event| {
            let Some(this) = Self::strong(&weak) else {
                return;
            };
            if this.inner.syncing.get() {
                return;
            }
            let Some(id) = mirror_id(&event) else {
                return;
            };
            (this.inner.callbacks.action)(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: NodeId(id),
                data: None,
            });
            let text = this
                .inner
                .mirror
                .try_borrow()
                .is_ok_and(|m| m.is_text_field(id));
            if text && let Ok(backend) = this.inner.backend.try_borrow() {
                backend.give_back_focus();
            }
        })?;
        let weak = self.weak();
        let root = host.clone();
        self.keep(host, "focusout", move |event| {
            let Some(this) = Self::strong(&weak) else {
                return;
            };
            if this.inner.syncing.get() {
                return;
            }
            let into_mirror = event
                .dyn_ref::<web_sys::FocusEvent>()
                .and_then(web_sys::FocusEvent::related_target)
                .is_some_and(|t| {
                    t.dyn_ref::<web_sys::Node>()
                        .is_some_and(|n| root.contains(Some(n)))
                });
            if !into_mirror && let Ok(mut mirror) = this.inner.mirror.try_borrow_mut() {
                mirror.focus_lost();
            }
        })
    }

    fn add_button(
        &self,
        document: &Document,
        container: &HtmlElement,
        config: &crate::Config,
    ) -> Result<(), wasm_bindgen::JsValue> {
        let button: HtmlElement = document.create_element("button")?.dyn_into()?;
        button.set_attribute("type", "button")?;
        button.set_text_content(Some(&config.enable_label));
        button.style().set_css_text(BUTTON_HIDDEN);
        container.insert_before(&button, container.first_child().as_ref())?;
        let target: &web_sys::EventTarget = button.as_ref();
        let b = button.clone();
        self.keep(target, "focus", move |_| {
            b.style().set_css_text(BUTTON_SHOWN)
        })?;
        let b = button.clone();
        self.keep(target, "blur", move |_| {
            b.style().set_css_text(BUTTON_HIDDEN)
        })?;
        let weak = self.weak();
        let remember = config.on_enable.clone();
        self.keep(target, "click", move |_| {
            let Some(this) = Self::strong(&weak) else {
                return;
            };
            this.activate();
            remember();
            if let Some(b) = this.inner.button.borrow_mut().take() {
                b.remove();
            }
            (this.inner.on_enabled)();
        })?;
        *self.inner.button.borrow_mut() = Some(button);
        Ok(())
    }

    fn activate(&self) {
        if !self.inner.active.replace(true) {
            (self.inner.callbacks.activate)();
        }
    }

    /// Applies one tree from GPUI. `scale` is the window's device pixel ratio.
    pub fn update(&self, update: TreeUpdate, scale: f64) {
        if !self.inner.active.get() {
            return;
        }
        let ops = self.inner.mirror.borrow_mut().update(update, scale);
        if ops.is_empty() {
            return;
        }
        let (failed, lost) = {
            let mut backend = self.inner.backend.borrow_mut();
            let failed = apply(&ops, &mut *backend);
            (failed, std::mem::take(&mut backend.lost))
        };
        if let Some(id) = failed {
            self.inner.mirror.borrow_mut().focus_failed(id);
        }
        if lost {
            self.inner.mirror.borrow_mut().focus_lost();
        }
    }
}
