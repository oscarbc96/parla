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
