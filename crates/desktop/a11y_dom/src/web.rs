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
}

impl DomBackend {
    fn el(&self, id: Id) -> Option<&HtmlElement> {
        self.table.get(id)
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
            while let Some(child) = old.first_child() {
                let _ = el.append_child(&child);
            }
            let _ = old.replace_with_with_node_1(&el);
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
        for gone in self.table.set_children(id, children) {
            if let Some(c) = self.el(gone)
                && c.parent_node().as_ref() == Some(parent.as_ref())
            {
                let _ = parent.remove_child(c);
            }
        }
        // Walk the wanted order against what is there: leave what is in
        // place, insert (or move) what is not, drop the strays.
        let mut cursor = parent.first_child();
        for c in children {
            let Some(el) = self.el(*c) else { continue };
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
    }

    fn remove(&mut self, id: Id) {
        if let Some(el) = self.el(id) {
            el.remove();
        }
        self.table.remove_subtree(id);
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

struct Inner {
    mirror: RefCell<Mirror>,
    backend: RefCell<DomBackend>,
    active: Cell<bool>,
    callbacks: Callbacks,
    button: RefCell<Option<HtmlElement>>,
    closures: RefCell<Vec<Closure<dyn FnMut(web_sys::Event)>>>,
    on_enabled: Box<dyn Fn()>,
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
    /// bridge starts on and there is no button. `on_enabled` runs after the
    /// button is pressed (the page gives focus back to its text input).
    pub fn new(
        document: &Document,
        container: &HtmlElement,
        callbacks: Callbacks,
        on_enabled: Box<dyn Fn()>,
    ) -> Result<Self, wasm_bindgen::JsValue> {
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
                }),
                active: Cell::new(false),
                callbacks,
                button: RefCell::new(None),
                closures: RefCell::new(Vec::new()),
                on_enabled,
            }),
        };
        this.listen_clicks(&host)?;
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
            let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let Ok(Some(hit)) = target.closest(&format!("[{ID_ATTR}]")) else {
                return;
            };
            let Some(id) = hit
                .get_attribute(ID_ATTR)
                .and_then(|v| v.parse::<u64>().ok())
            else {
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
        if !ops.is_empty() {
            apply(&ops, &mut *self.inner.backend.borrow_mut());
        }
    }
}
