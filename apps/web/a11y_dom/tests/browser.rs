//! The bridge in a real page: where the button sits, and that a closed window
//! frees it. Fixture page only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use a11y_dom::{Callbacks, Config, WebA11y};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{Document, HtmlElement};

wasm_bindgen_test_configure!(run_in_browser);

struct Page {
    document: Document,
    body: HtmlElement,
    canvas: HtmlElement,
    input: HtmlElement,
}

/// The canvas and the hidden input at the end of the body, the way the app
/// builds it (the test runner's own output stays where it is).
fn page() -> Page {
    // The choice is page-wide state: every test starts without a remembered one.
    a11y_dom::configure(Config {
        enable_label: "Enable accessibility".into(),
        input_label: "Text input".into(),
        remembered: false,
        on_enable: Rc::new(|| {}),
    });
    let document = web_sys::window().unwrap().document().unwrap();
    let body = document.body().unwrap();
    let make = |tag: &str| -> HtmlElement {
        let el: HtmlElement = document.create_element(tag).unwrap().dyn_into().unwrap();
        body.append_child(&el).unwrap();
        el
    };
    // Earlier tests leave their elements (and focus) in the shared page.
    if let Some(active) = document.active_element() {
        let _ = active.dyn_into::<HtmlElement>().map(|el| el.blur());
    }
    let canvas = make("canvas");
    let input = make("textarea");
    Page {
        document,
        body,
        canvas,
        input,
    }
}

fn callbacks(activations: &Rc<Cell<u32>>) -> Callbacks {
    let counter = activations.clone();
    Callbacks {
        activate: Box::new(move || counter.set(counter.get() + 1)),
        action: Box::new(|_| {}),
    }
}

#[wasm_bindgen_test]
fn the_button_is_first_in_the_page_before_the_canvas_and_the_input() {
    let p = page();
    let activations = Rc::new(Cell::new(0));
    let _bridge = WebA11y::new(
        &p.document,
        &p.body,
        &p.input,
        false,
        callbacks(&activations),
        Box::new(|| {}),
    )
    .unwrap();
    let button = p.body.first_element_child().unwrap();
    assert_eq!(button.tag_name(), "BUTTON");
    for later in [&p.canvas, &p.input] {
        let after = button.compare_document_position(later);
        assert_ne!(after & web_sys::Node::DOCUMENT_POSITION_FOLLOWING, 0);
    }
    // Pressing it turns the bridge on once and takes the button away.
    button.dyn_into::<HtmlElement>().unwrap().click();
    assert_eq!(activations.get(), 1);
    assert_ne!(p.body.first_element_child().unwrap().tag_name(), "BUTTON");
}

#[wasm_bindgen_test]
fn a_dropped_bridge_is_freed_and_leaves_the_page() {
    let p = page();
    let activations = Rc::new(Cell::new(0));
    let before = p.body.child_element_count();
    let bridge = WebA11y::new(
        &p.document,
        &p.body,
        &p.input,
        false,
        callbacks(&activations),
        Box::new(|| {}),
    )
    .unwrap();
    // The callbacks hold one clone of the counter, the test the other.
    assert_eq!(Rc::strong_count(&activations), 2);
    drop(bridge);
    assert_eq!(
        Rc::strong_count(&activations),
        1,
        "the page's listeners kept the bridge alive"
    );
    assert_eq!(
        p.body.child_element_count(),
        before,
        "the mirror and the button are gone"
    );
}

/// A bridge that is already on (the choice was remembered), and the actions
/// it sends to GPUI.
type Actions = Rc<RefCell<Vec<(Action, u64)>>>;

/// How often the page gave the keyboard back to the text input.
type Refocuses = Rc<Cell<u32>>;

fn running_on(p: &Page, touch: bool) -> (WebA11y, Actions, Refocuses) {
    a11y_dom::configure(Config {
        enable_label: "Enable".into(),
        input_label: "Text input".into(),
        remembered: true,
        on_enable: Rc::new(|| {}),
    });
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = actions.clone();
    let refocuses = Rc::new(Cell::new(0));
    let count = refocuses.clone();
    let input: HtmlElement = p.input.clone();
    let bridge = WebA11y::new(
        &p.document,
        &p.body,
        &p.input,
        touch,
        Callbacks {
            activate: Box::new(|| {}),
            action: Box::new(move |r: ActionRequest| {
                sink.borrow_mut().push((r.action, r.target_node.0))
            }),
        },
        Box::new(move || {
            // What the page does: blur if focused, then focus.
            count.set(count.get() + 1);
            let _ = input.blur();
            let _ = input.focus();
        }),
    )
    .unwrap();
    (bridge, actions, refocuses)
}

fn running(p: &Page) -> (WebA11y, Actions) {
    let (bridge, actions, _) = running_on(p, false);
    (bridge, actions)
}

fn window(focus: u64) -> TreeUpdate {
    let mut button = Node::new(Role::Button);
    button.set_label("Send");
    button.add_action(Action::Focus);
    let mut other = Node::new(Role::Button);
    other.set_label("Cancel");
    other.add_action(Action::Focus);
    let mut field = Node::new(Role::TextInput);
    field.set_label("Message");
    field.add_action(Action::Focus);
    let mut search = Node::new(Role::SearchInput);
    search.set_label("Search");
    search.add_action(Action::Focus);
    let mut root = Node::new(Role::Window);
    root.set_label("Parla");
    root.set_children(vec![NodeId(2), NodeId(3), NodeId(4), NodeId(5)]);
    TreeUpdate {
        nodes: vec![
            (NodeId(1), root),
            (NodeId(2), button),
            (NodeId(3), other),
            (NodeId(4), field),
            (NodeId(5), search),
        ],
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(focus),
    }
}

fn mirror_el(p: &Page, id: u64) -> HtmlElement {
    p.document
        .query_selector(&format!("[data-a11y-id=\"{id}\"]"))
        .unwrap()
        .unwrap()
        .dyn_into()
        .unwrap()
}

fn active(p: &Page) -> Option<web_sys::Element> {
    p.document.active_element()
}

#[wasm_bindgen_test]
fn the_trees_focus_moves_dom_focus_without_telling_gpui() {
    let p = page();
    let (bridge, actions) = running(&p);
    bridge.update(window(1), 1.0);
    bridge.update(window(2), 1.0);
    assert_eq!(active(&p).as_ref(), Some(mirror_el(&p, 2).as_ref()));
    bridge.update(window(3), 1.0);
    assert_eq!(active(&p).as_ref(), Some(mirror_el(&p, 3).as_ref()));
    assert!(
        actions.borrow().is_empty(),
        "the bridge's own focus moves are not the user's: {:?}",
        actions.borrow()
    );
}

#[wasm_bindgen_test]
fn a_focus_the_user_moved_goes_to_gpui() {
    let p = page();
    let (bridge, actions) = running(&p);
    bridge.update(window(1), 1.0);
    mirror_el(&p, 3).focus().unwrap();
    assert_eq!(*actions.borrow(), [(Action::Focus, 3)]);
}

#[wasm_bindgen_test]
fn a_focused_text_field_leaves_dom_focus_on_the_named_text_input() {
    let p = page();
    let (bridge, _) = running(&p);
    bridge.update(window(2), 1.0);
    bridge.update(window(4), 1.0);
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    assert_eq!(
        p.input.get_attribute("aria-label").as_deref(),
        Some("Message")
    );
    assert_eq!(
        mirror_el(&p, 4).get_attribute("aria-hidden").as_deref(),
        Some("true")
    );
    bridge.update(window(1), 1.0);
    assert_eq!(
        p.input.get_attribute("aria-label").as_deref(),
        Some("Parla")
    );
    assert!(mirror_el(&p, 4).get_attribute("aria-hidden").is_none());
}

fn keyboard(kind: &str, key: &str) -> web_sys::KeyboardEvent {
    let init = web_sys::KeyboardEventInit::new();
    init.set_key(key);
    init.set_bubbles(true);
    init.set_cancelable(true);
    web_sys::KeyboardEvent::new_with_keyboard_event_init_dict(kind, &init).unwrap()
}

type KeyClosure = wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>;

/// The page's body listener: counts what `route_key` lets through.
struct BodyKeys {
    body: HtmlElement,
    seen: Rc<RefCell<Vec<(String, KeySource)>>>,
    closures: Vec<(&'static str, KeyClosure)>,
}

use a11y_dom::KeySource;

impl BodyKeys {
    fn new(p: &Page) -> Self {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut closures = Vec::new();
        for kind in ["keydown", "keyup"] {
            let input: web_sys::EventTarget = p.input.clone().into();
            let log = seen.clone();
            let closure = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
                move |e: web_sys::Event| {
                    if let Some(source) = a11y_dom::route_key(&e, &input) {
                        log.borrow_mut().push((e.type_(), source));
                    }
                },
            );
            p.body
                .add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())
                .unwrap();
            closures.push((kind, closure));
        }
        Self {
            body: p.body.clone(),
            seen,
            closures,
        }
    }
}

impl Drop for BodyKeys {
    fn drop(&mut self) {
        for (kind, closure) in &self.closures {
            let _ = self
                .body
                .remove_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
        }
    }
}

#[wasm_bindgen_test]
fn a_key_on_the_text_input_is_delivered_once() {
    let p = page();
    let (_bridge, _) = running(&p);
    let keys = BodyKeys::new(&p);
    p.input.dispatch_event(&keyboard("keydown", "a")).unwrap();
    assert_eq!(
        *keys.seen.borrow(),
        [("keydown".to_owned(), KeySource::Input)]
    );
}

#[wasm_bindgen_test]
fn a_key_in_a_foreign_input_is_ignored() {
    let p = page();
    let (_bridge, _) = running(&p);
    let keys = BodyKeys::new(&p);
    let foreign: HtmlElement = p
        .document
        .create_element("input")
        .unwrap()
        .dyn_into()
        .unwrap();
    p.body.append_child(&foreign).unwrap();
    foreign.dispatch_event(&keyboard("keydown", "a")).unwrap();
    foreign.dispatch_event(&keyboard("keyup", "a")).unwrap();
    p.canvas.dispatch_event(&keyboard("keydown", "a")).unwrap();
    foreign.remove();
    assert!(keys.seen.borrow().is_empty(), "{:?}", keys.seen.borrow());
}

#[wasm_bindgen_test]
fn enter_and_space_on_a_mirror_element_are_kept_from_the_page_and_keyup_arrives() {
    let p = page();
    let (bridge, _) = running(&p);
    bridge.update(window(2), 1.0);
    let keys = BodyKeys::new(&p);
    let el = mirror_el(&p, 2);
    for key in ["Enter", " "] {
        let down = keyboard("keydown", key);
        el.dispatch_event(&down).unwrap();
        assert!(down.default_prevented(), "{key:?} must not reach the page");
        el.dispatch_event(&keyboard("keyup", key)).unwrap();
    }
    // Other keys keep the page's default (Tab, arrows, browser shortcuts).
    let tab = keyboard("keydown", "Tab");
    el.dispatch_event(&tab).unwrap();
    assert!(!tab.default_prevented());
    let seen = keys.seen.borrow();
    assert_eq!(seen.iter().filter(|(k, _)| k == "keyup").count(), 2);
    assert_eq!(seen.len(), 5);
    assert!(seen.iter().all(|(_, s)| *s == KeySource::Mirror));
}

#[wasm_bindgen_test]
fn enter_on_the_text_input_is_not_touched_by_the_router() {
    let p = page();
    let (_bridge, _) = running(&p);
    let _keys = BodyKeys::new(&p);
    let down = keyboard("keydown", "Enter");
    p.input.dispatch_event(&down).unwrap();
    assert!(!down.default_prevented());
}

#[wasm_bindgen_test]
fn a_screen_reader_landing_on_another_text_field_hands_the_keyboard_back() {
    let p = page();
    let (bridge, actions, _) = running_on(&p, false);
    bridge.update(window(4), 1.0);
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    // The reader's cursor moves onto the search field's element.
    mirror_el(&p, 5).focus().unwrap();
    assert_eq!(*actions.borrow(), [(Action::Focus, 5)]);
    assert_eq!(
        active(&p).as_ref(),
        Some(p.input.as_ref()),
        "paste, composition and IME input need the text input"
    );
    // GPUI follows: the new field is named on the input.
    bridge.update(window(5), 1.0);
    assert_eq!(
        p.input.get_attribute("aria-label").as_deref(),
        Some("Search")
    );
    assert_eq!(p.input.get_attribute("role").as_deref(), Some("searchbox"));
    bridge.update(window(2), 1.0);
    assert!(p.input.get_attribute("role").is_none());
}

#[wasm_bindgen_test]
fn moving_between_text_fields_focuses_the_input_anew_without_telling_gpui() {
    let p = page();
    let (bridge, actions, refocuses) = running_on(&p, false);
    bridge.update(window(4), 1.0);
    let before = refocuses.get();
    bridge.update(window(5), 1.0);
    assert_eq!(refocuses.get(), before + 1);
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    assert!(actions.borrow().is_empty(), "{:?}", actions.borrow());
}

#[wasm_bindgen_test]
fn a_touch_device_keeps_its_soft_keyboard_between_text_fields() {
    let p = page();
    let (bridge, _, refocuses) = running_on(&p, true);
    bridge.update(window(4), 1.0);
    let before = refocuses.get();
    bridge.update(window(5), 1.0);
    assert_eq!(refocuses.get(), before, "a blur would close the keyboard");
}

#[wasm_bindgen_test]
fn removing_the_focused_element_gives_focus_back_without_telling_gpui() {
    let p = page();
    let (bridge, actions, _) = running_on(&p, false);
    bridge.update(window(2), 1.0);
    assert_eq!(active(&p).as_ref(), Some(mirror_el(&p, 2).as_ref()));
    let mut root = Node::new(Role::Window);
    root.set_label("Parla");
    root.set_children(vec![NodeId(3)]);
    let mut other = Node::new(Role::Button);
    other.set_label("Cancel");
    other.add_action(Action::Focus);
    bridge.update(
        TreeUpdate {
            nodes: vec![(NodeId(1), root), (NodeId(3), other)],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        },
        1.0,
    );
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    assert!(
        actions.borrow().is_empty(),
        "giving focus back is the bridge's move: {:?}",
        actions.borrow()
    );
}

#[wasm_bindgen_test]
fn a_press_on_the_canvas_that_changes_no_focus_is_put_right_by_the_next_frame() {
    let p = page();
    let (bridge, actions, _) = running_on(&p, false);
    bridge.update(window(2), 1.0);
    // The pointer press hands DOM focus to the text input; GPUI's focus stays.
    p.input.focus().unwrap();
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    assert!(actions.borrow().is_empty());
    bridge.update(window(2), 1.0);
    assert_eq!(active(&p).as_ref(), Some(mirror_el(&p, 2).as_ref()));
    assert!(actions.borrow().is_empty(), "{:?}", actions.borrow());
}

#[wasm_bindgen_test]
fn the_text_input_has_a_name_before_the_bridge_is_enabled() {
    let p = page();
    p.document.set_title("");
    let activations = Rc::new(Cell::new(0));
    let _bridge = WebA11y::new(
        &p.document,
        &p.body,
        &p.input,
        false,
        callbacks(&activations),
        Box::new(|| {}),
    )
    .unwrap();
    assert_eq!(
        p.input.get_attribute("aria-label").as_deref(),
        Some("Text input")
    );
    p.document.set_title("Parla");
    let again = page();
    let _bridge = WebA11y::new(
        &again.document,
        &again.body,
        &again.input,
        false,
        callbacks(&activations),
        Box::new(|| {}),
    )
    .unwrap();
    assert_eq!(
        again.input.get_attribute("aria-label").as_deref(),
        Some("Parla")
    );
    p.document.set_title("");
}

#[wasm_bindgen_test]
fn an_element_that_cannot_take_focus_leaves_it_on_the_text_input() {
    let p = page();
    let (bridge, actions, _) = running_on(&p, false);
    bridge.update(window(1), 1.0);
    // The page lost the element (something detached it).
    mirror_el(&p, 2).remove();
    bridge.update(window(2), 1.0);
    assert_eq!(active(&p).as_ref(), Some(p.input.as_ref()));
    assert!(actions.borrow().is_empty());
}

#[wasm_bindgen_test]
fn the_page_can_tell_whether_focus_is_on_the_mirror() {
    let p = page();
    let (bridge, _) = running(&p);
    bridge.update(window(2), 1.0);
    assert!(a11y_dom::in_mirror(active(&p).as_ref().unwrap()));
    p.input.focus().unwrap();
    assert!(!a11y_dom::in_mirror(active(&p).as_ref().unwrap()));
}

/// A window with two buttons (2 and 3) in the given order.
fn two_buttons(order: [u64; 2], focus: u64) -> TreeUpdate {
    let mut root = Node::new(Role::Window);
    root.set_label("Parla");
    root.set_children(order.iter().map(|id| NodeId(*id)).collect::<Vec<_>>());
    let mut nodes = vec![(NodeId(1), root)];
    for id in [2, 3] {
        let mut button = Node::new(Role::Button);
        button.set_label(format!("Button {id}"));
        button.add_action(Action::Focus);
        nodes.push((NodeId(id), button));
    }
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(focus),
    }
}

#[wasm_bindgen_test]
fn moving_the_focused_element_ahead_of_a_sibling_keeps_the_keyboard() {
    let p = page();
    let (bridge, actions) = running(&p);
    bridge.update(two_buttons([2, 3], 3), 1.0);
    assert_eq!(active(&p).as_ref(), Some(mirror_el(&p, 3).as_ref()));
    // The focused row is bumped to the top: the browser drops focus on a move.
    bridge.update(two_buttons([3, 2], 3), 1.0);
    let focused = active(&p).expect("an active element");
    let on_button = active(&p).as_ref() == Some(mirror_el(&p, 3).as_ref());
    let on_input = active(&p).as_ref() == Some(p.input.as_ref());
    assert!(
        on_button || on_input,
        "focus fell to {}",
        focused.tag_name()
    );
    let keys = BodyKeys::new(&p);
    focused.dispatch_event(&keyboard("keydown", "a")).unwrap();
    assert_eq!(keys.seen.borrow().len(), 1, "the key was not routed");
    assert!(
        actions.borrow().is_empty(),
        "the bridge's own move is not the user's: {:?}",
        actions.borrow()
    );
}

#[wasm_bindgen_test]
fn a_foreign_input_keeps_focus_when_the_tree_focus_moves() {
    let p = page();
    let (bridge, actions) = running(&p);
    bridge.update(window(2), 1.0);
    let foreign: HtmlElement = p
        .document
        .create_element("input")
        .unwrap()
        .dyn_into()
        .unwrap();
    p.body.append_child(&foreign).unwrap();
    foreign.focus().unwrap();
    bridge.update(window(3), 1.0);
    let kept = active(&p).as_ref() == Some(foreign.as_ref());
    foreign.remove();
    assert!(kept, "the page's own input lost focus");
    assert!(actions.borrow().is_empty(), "{:?}", actions.borrow());
}
