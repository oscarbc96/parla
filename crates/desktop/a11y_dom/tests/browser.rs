//! The bridge in a real page: where the button sits, and that a closed window
//! frees it. Fixture page only.

use std::cell::Cell;
use std::rc::Rc;

use a11y_dom::{Callbacks, WebA11y};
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
    let document = web_sys::window().unwrap().document().unwrap();
    let body = document.body().unwrap();
    let make = |tag: &str| -> HtmlElement {
        let el: HtmlElement = document.create_element(tag).unwrap().dyn_into().unwrap();
        body.append_child(&el).unwrap();
        el
    };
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
