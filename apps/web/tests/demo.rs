//! The demo page: the invented workspace with no server and no sign-in.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::cid;
use domain::test_support::demo::{CONVERSATION, SEARCH};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use native_web::MemoryKeyValue;
use parla_web::{BootConfig, Mode, Resume, Shell, WebRoot, demo};

use crate::support::{flow, no_eraser};

fn root(cx: &mut TestAppContext) -> (Entity<WebRoot>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
    });
    let config = BootConfig::from_page(
        Some("demo"),
        "https://justparla.com/demo/",
        "https://justparla.com",
    )
    .unwrap();
    let flow = flow(Arc::new(MemoryKeyValue::default()));
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(
            config,
            flow,
            demo::starter(1_750_000_000),
            no_eraser(),
            window,
            cx,
        )
    });
    root.update(cx, |r, cx| r.resume(Resume::Demo, cx));
    cx.run_until_parked();
    (root, cx)
}

fn shell(root: &Entity<WebRoot>, cx: &mut VisualTestContext) -> Entity<Shell> {
    root.read_with(cx, |r, _| r.shell().cloned().expect("the shell"))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

#[test]
fn the_demo_mode_is_named() {
    assert_eq!(Mode::parse("demo"), Some(Mode::Demo));
}

#[gpui::test]
fn it_opens_the_demo_conversation_without_signing_in(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    shell.read_with(cx, |s, _| {
        assert_eq!(s.conversation(), Some(&cid(CONVERSATION)))
    });
    assert!(cx.debug_bounds("open-search").is_some());
    assert!(
        cx.debug_bounds("sign-out").is_none(),
        "nothing to sign out of"
    );
}

#[gpui::test]
fn a_note_says_it_is_a_demo_and_links_to_download(cx: &mut TestAppContext) {
    let (_, cx) = root(cx);
    assert!(cx.debug_bounds("demo-note").is_some());
    click(cx, "demo-download");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://justparla.com/downloads/")
    );
}

#[gpui::test]
fn the_thread_search_and_switcher_work(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    let thread = domain::test_support::demo::thread_root(1_750_000_000);
    let selector: &'static str = format!("thread-open-{}", thread.ts.0).leak();
    click(cx, selector);
    assert!(shell.read_with(cx, |s, _| s.thread_panel().is_some()));
    click(cx, "open-search");
    let panel = shell.read_with(cx, |s, _| s.search_panel().cloned().expect("search"));
    panel.update(cx, |p, cx| p.set_query(SEARCH, cx));
    // The query waits out the search debounce.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, cx| !p.hits(cx).is_empty()));
    cx.simulate_keystrokes("escape secondary-k");
    cx.run_until_parked();
    assert!(shell.read_with(cx, |s, _| s.switcher().is_some()));
}
