//! The signed-in window: the address bar picks the conversation, the pane
//! follows the selection and tells the page when it changes.

use std::sync::Arc;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, ShellEvent, WebSession};

fn shell(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext, Arc<FakeProvider>) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(session, "w1".into(), cx));
    (shell, cx, fake)
}

#[gpui::test]
fn nothing_is_open_until_the_address_names_a_conversation(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.read_with(cx, |s, _| assert!(s.conversation().is_none()));
}

#[gpui::test]
fn the_address_opens_a_conversation(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c1"))));
}

#[gpui::test]
fn another_workspace_in_the_address_is_ignored(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "other".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert!(s.conversation().is_none()));
}

#[gpui::test]
fn picking_a_conversation_moves_the_address(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            log.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        *seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Conversation {
            ws: "w1".into(),
            conv: "c1".into()
        })]
    );
}

fn route(c: &str) -> Route {
    Route::Conversation {
        ws: "w1".into(),
        conv: c.into(),
    }
}

#[gpui::test]
fn an_unknown_conversation_is_not_found_and_asks_the_server_nothing(cx: &mut TestAppContext) {
    let (shell, cx, fake) = shell(cx);
    let before = fake.request_count();
    shell.update(cx, |s, cx| s.set_route(&route("nope"), cx));
    cx.run_until_parked();
    shell.read_with(cx, |s, _| {
        assert!(s.conversation().is_none());
        assert_eq!(s.not_found(), Some(&cid("nope")));
    });
    assert_eq!(fake.request_count(), before, "no window opened for a guess");
    // A real one clears it.
    shell.update(cx, |s, cx| s.set_route(&route("c1"), cx));
    cx.run_until_parked();
    shell.read_with(cx, |s, _| {
        assert_eq!(s.conversation(), Some(&cid("c1")));
        assert!(s.not_found().is_none());
    });
}

#[gpui::test]
fn home_and_workspace_routes_close_the_pane(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    for away in [Route::Home, Route::Workspace { ws: "w1".into() }] {
        shell.update(cx, |s, cx| s.set_route(&route("c1"), cx));
        cx.run_until_parked();
        shell.read_with(cx, |s, _| assert!(s.conversation().is_some()));
        shell.update(cx, |s, cx| s.set_route(&away, cx));
        cx.run_until_parked();
        shell.read_with(cx, |s, _| assert!(s.conversation().is_none(), "{away:?}"));
    }
}

#[gpui::test]
fn picking_the_open_conversation_again_restores_the_address(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            log.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(seen.lock().unwrap().len(), 2, "{:?}", seen.lock().unwrap());
}

#[gpui::test]
fn an_address_that_comes_before_the_bootstrap_waits_for_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    let fake = Arc::new(p);
    fake.hold(domain::test_support::Op::Bootstrap);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(session, "w1".into(), cx));
    shell.update(cx, |s, cx| s.set_route(&route("c1"), cx));
    cx.run_until_parked();
    shell.read_with(cx, |s, _| {
        assert!(s.conversation().is_none());
        assert!(
            s.not_found().is_none(),
            "not judged before the list is known"
        );
    });
    fake.release();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c1"))));
}

/// A view that draws one marker, for the side and overlay slots.
struct Marker(&'static str);

impl gpui::Render for Marker {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::prelude::*;
        let id = self.0;
        gpui::div()
            .debug_selector(move || id.to_string())
            .size(themes::metrics::LAYOUT_SIDEBAR)
    }
}

fn open_slots(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let side = cx.new(|_| Marker("side-marker"));
    let over = cx.new(|_| Marker("overlay-marker"));
    shell.update_in(cx, |s, window, cx| {
        s.set_side(Some(side.into()), window, cx);
        s.set_overlay(Some(over.into()), window, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_side_panel_and_the_overlay_draw_when_set(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("side-marker").is_none());
    assert!(cx.debug_bounds("overlay-marker").is_none());
    open_slots(&shell, cx);
    assert!(cx.debug_bounds("side-marker").is_some());
    assert!(cx.debug_bounds("overlay-marker").is_some());
}

#[gpui::test]
fn escape_closes_the_overlay_first_then_the_side_panel(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_slots(&shell, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("overlay-marker").is_none());
    assert!(cx.debug_bounds("side-marker").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("side-marker").is_none());
}
