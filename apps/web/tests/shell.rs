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
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, "w1".into(), window, cx));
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
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, "w1".into(), window, cx));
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
struct Marker(&'static str, gpui::FocusHandle);

impl gpui::Focusable for Marker {
    fn focus_handle(&self, _: &gpui::App) -> gpui::FocusHandle {
        self.1.clone()
    }
}

impl gpui::Render for Marker {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::prelude::*;
        let id = self.0;
        gpui::div()
            .id(id)
            .track_focus(&self.1)
            .debug_selector(move || id.to_string())
            .size(themes::metrics::layout_sidebar())
    }
}

fn marker(cx: &mut VisualTestContext, id: &'static str) -> Entity<Marker> {
    cx.new(|cx| Marker(id, cx.focus_handle()))
}

fn set_overlay(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: Option<&'static str>) {
    let over = id.map(|id| {
        let m = marker(cx, id);
        let h = m.read_with(cx, |m, _| m.1.clone());
        (m.into(), h)
    });
    shell.update_in(cx, |s, window, cx| s.set_overlay(over, window, cx));
    cx.run_until_parked();
}

fn set_side(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: Option<&'static str>) {
    let side = id.map(|id| marker(cx, id).into());
    shell.update_in(cx, |s, window, cx| s.set_side(side, window, cx));
    cx.run_until_parked();
}

fn open_slots(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    set_side(shell, cx, Some("side-marker"));
    set_overlay(shell, cx, Some("overlay-marker"));
}

fn open_conversation(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    shell.update(cx, |s, cx| s.set_route(&route("c1"), cx));
    cx.run_until_parked();
}

fn focus_composer(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> gpui::FocusHandle {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let handle = composer.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();
    handle
}

fn composer_text(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    composer.read_with(cx, |c, cx| c.text(cx).to_string())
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

#[gpui::test]
fn the_overlay_blocks_the_pointer_for_what_is_under_it(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    set_overlay(&shell, cx, Some("overlay-marker"));
    let row = cx.debug_bounds("sidebar-row-c1").expect("the row is drawn");
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert!(s.conversation().is_none()));
    set_overlay(&shell, cx, None);
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c1"))));
}

#[gpui::test]
fn an_overlay_takes_focus_from_the_composer_and_gives_it_back(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    let handle = focus_composer(&shell, cx);
    assert!(cx.update(|window, _| handle.is_focused(window)));
    set_overlay(&shell, cx, Some("overlay-marker"));
    assert!(!cx.update(|window, _| handle.is_focused(window)));
    cx.simulate_input("x");
    assert_eq!(composer_text(&shell, cx), "");
    set_overlay(&shell, cx, None);
    assert!(cx.update(|window, _| handle.is_focused(window)));
    cx.simulate_input("y");
    assert_eq!(composer_text(&shell, cx), "y");
}

#[gpui::test]
fn escape_that_closes_the_overlay_gives_the_composer_its_focus_back(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    let handle = focus_composer(&shell, cx);
    set_overlay(&shell, cx, Some("overlay-marker"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("overlay-marker").is_none());
    assert!(cx.update(|window, _| handle.is_focused(window)));
}

#[gpui::test]
fn a_click_on_blank_space_keeps_the_composer_focus_with_no_slot_open(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    let handle = focus_composer(&shell, cx);
    // The corner of the sidebar's footer: no view there takes focus.
    cx.simulate_click(
        gpui::point(gpui::px(2.0), gpui::px(1078.0)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(cx.update(|window, _| handle.is_focused(window)));
}

#[gpui::test]
fn escape_with_no_slot_open_is_not_consumed(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    focus_composer(&shell, cx);
    let consumed = cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx)
    });
    assert!(!consumed);
}

#[gpui::test]
fn escape_with_the_composer_focused_closes_the_side_panel(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    let handle = focus_composer(&shell, cx);
    set_side(&shell, cx, Some("side-marker"));
    assert!(cx.update(|window, _| handle.is_focused(window)));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("side-marker").is_none());
}

#[gpui::test]
fn the_layout_is_the_same_after_the_slots_are_cleared(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    open_conversation(&shell, cx);
    let before = (
        cx.debug_bounds("sidebar-row-c1"),
        cx.debug_bounds("main-timeline"),
    );
    assert!(before.0.is_some() && before.1.is_some());
    open_slots(&shell, cx);
    set_overlay(&shell, cx, None);
    set_side(&shell, cx, None);
    let after = (
        cx.debug_bounds("sidebar-row-c1"),
        cx.debug_bounds("main-timeline"),
    );
    assert_eq!(before, after);
}

#[gpui::test]
fn the_shell_draws_both_its_landmarks(cx: &mut TestAppContext) {
    // The test platform builds no accessibility tree, so the render takes
    // its roles from `landmarks()` (one source; see `the_root_has_exactly_one_main_in_every_phase`
    // in `root.rs`); here each landmark is drawn, with and without a conversation.
    let (shell, cx, _) = shell(cx);
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |s, _| s.landmarks()),
        [gpui::Role::Navigation, gpui::Role::Main]
    );
    assert!(cx.debug_bounds("landmark-navigation").is_some());
    assert!(cx.debug_bounds("landmark-main").is_some());
    open_conversation(&shell, cx);
    assert!(cx.debug_bounds("landmark-navigation").is_some());
    assert!(cx.debug_bounds("landmark-main").is_some());
}
