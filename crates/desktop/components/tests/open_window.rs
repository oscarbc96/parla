//! `open_then` hands the window's handle over once the open task has run.

use std::{cell::RefCell, rc::Rc};

use gpui::{AppContext as _, Context, IntoElement, Render, TestAppContext, Window, div};

struct Root;

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn the_callback_runs_with_the_handle_after_the_task(cx: &mut TestAppContext) {
    let got: Rc<RefCell<Option<gpui::WindowHandle<Root>>>> = Rc::default();
    let sink = got.clone();
    cx.update(|cx| {
        components::open_window::open_then(
            cx,
            gpui::WindowOptions::default(),
            |_, cx| cx.new(|_| Root),
            move |handle, _| *sink.borrow_mut() = handle,
        );
    });
    assert!(got.borrow().is_none(), "the window opens in a later turn");
    cx.run_until_parked();
    let handle = got.borrow().expect("the window opened");
    assert!(cx.update(|cx| handle.entity(cx).is_ok()));
}

#[test]
fn a_cancelled_request_finishes_false_and_frees_the_slot() {
    use components::open_window::Opening;
    let mut o = Opening::default();
    assert!(!o.busy());
    let first = o.begin();
    assert!(o.busy());
    o.cancel();
    assert!(!o.busy(), "a new request may start at once");
    let second = o.begin();
    assert!(!o.finish(first), "the cancelled window is not wanted");
    assert!(o.busy(), "the newer request is still in flight");
    assert!(o.finish(second));
    assert!(!o.busy());
}

#[gpui::test]
fn the_opened_hook_runs_before_the_callback(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static HOOKED: AtomicUsize = AtomicUsize::new(0);
    cx.update(|cx| {
        components::open_window::set_opened_hook(cx, |_| {
            HOOKED.fetch_add(1, Ordering::SeqCst);
        });
        components::open_window::open_then(
            cx,
            gpui::WindowOptions::default(),
            |_, cx| cx.new(|_| Root),
            |_, _| assert_eq!(HOOKED.load(Ordering::SeqCst), 1),
        );
    });
    cx.run_until_parked();
    assert_eq!(HOOKED.load(Ordering::SeqCst), 1);
}
