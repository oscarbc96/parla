//! A plugin panel whose body is a web page: the surface is made on the first
//! paint at the body's bounds, hidden while covered, not shown or behind the
//! header menu, and dropped on release or when the view moves to a window.

use std::cell::RefCell;
use std::rc::Rc;

use components::PluginPanel;
use components::plugin_panel::WindowChrome;
use components::plugin_web::{WebBody, WebFactory, WebSurface};
use gpui::{AppContext as _, Bounds, Entity, Pixels, TestAppContext, VisualTestContext};

#[derive(Default)]
struct Log {
    made: Vec<String>,
    bounds: Vec<Bounds<Pixels>>,
    visible: Vec<bool>,
    loads: Vec<String>,
    dropped: usize,
}

struct Fake(Rc<RefCell<Log>>);

impl WebSurface for Fake {
    fn set_bounds(&self, bounds: Bounds<Pixels>) {
        self.0.borrow_mut().bounds.push(bounds);
    }
    fn set_visible(&self, visible: bool) {
        self.0.borrow_mut().visible.push(visible);
    }
    fn load_url(&self, url: &str) {
        self.0.borrow_mut().loads.push(url.to_owned());
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.0.borrow_mut().dropped += 1;
    }
}

fn factory(log: &Rc<RefCell<Log>>, works: bool) -> WebFactory {
    let log = log.clone();
    Rc::new(move |url, _, _| {
        log.borrow_mut().made.push(url.to_owned());
        works.then(|| Box::new(Fake(log.clone())) as Box<dyn WebSurface>)
    })
}

fn setup(
    cx: &mut TestAppContext,
    works: bool,
) -> (
    Entity<PluginPanel>,
    WebBody,
    Rc<RefCell<Log>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log = Rc::new(RefCell::new(Log::default()));
    let (view, vcx) = cx
        .add_window_view(|_, cx| PluginPanel::new("p:1".into(), "Board".into(), "Page".into(), cx));
    let body = WebBody::new("https://example.org/", factory(&log, works));
    let set = body.clone();
    view.update(vcx, |p, cx| p.set_web(Some(set), cx));
    vcx.run_until_parked();
    (view, body, log, vcx)
}

fn repaint(view: &Entity<PluginPanel>, vcx: &mut VisualTestContext) {
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
}

#[gpui::test]
fn the_surface_is_made_once_at_the_body_bounds(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, true);
    repaint(&view, vcx);
    let region = vcx.debug_bounds("plugin-panel-web").expect("body drawn");
    let log = log.borrow();
    assert_eq!(log.made, vec!["https://example.org/".to_owned()]);
    assert!(body.has_surface());
    assert_eq!(log.bounds.last().copied(), Some(region));
    assert_eq!(log.visible.last().copied(), Some(true));
}

#[gpui::test]
fn it_hides_while_covered_not_shown_or_behind_the_menu(cx: &mut TestAppContext) {
    let (_view, body, log, vcx) = setup(cx, true);
    let _ = vcx;
    assert!(body.is_visible());
    for (set, name) in [
        (
            Box::new(|b: &WebBody, on| b.set_covered(on)) as Box<dyn Fn(&WebBody, bool)>,
            "covered",
        ),
        (Box::new(|b, on| b.set_menu_open(on)), "menu"),
        (Box::new(|b, on| b.set_shown(!on)), "not shown"),
    ] {
        set(&body, true);
        assert!(!body.is_visible(), "{name}");
        assert_eq!(log.borrow().visible.last().copied(), Some(false), "{name}");
        set(&body, false);
        assert!(body.is_visible(), "{name}");
        assert_eq!(log.borrow().visible.last().copied(), Some(true), "{name}");
    }
}

#[gpui::test]
fn release_drops_the_surface_and_the_next_paint_makes_another(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, true);
    body.release();
    assert!(!body.has_surface());
    assert_eq!(log.borrow().dropped, 1);
    repaint(&view, vcx);
    assert!(body.has_surface());
    assert_eq!(log.borrow().made.len(), 2);
}

fn window_id(vcx: &mut VisualTestContext) -> gpui::WindowId {
    vcx.update(|window, _| window.window_handle().window_id())
}

#[gpui::test]
fn moving_to_a_window_drops_the_surface_and_the_docked_body_does_not_paint_again(
    cx: &mut TestAppContext,
) {
    let (view, body, log, vcx) = setup(cx, true);
    let docked = window_id(vcx);
    assert_eq!(body.owner(), Some(docked));
    view.update(vcx, |p, cx| {
        p.set_window_chrome(
            Some(WindowChrome {
                workspace: "Team".into(),
                lights: false,
            }),
            cx,
        )
    });
    // The surface of the main window is gone and the docked body, still
    // drawn there until the right column lets go, makes no new one.
    repaint(&view, vcx);
    repaint(&view, vcx);
    assert_eq!(log.borrow().dropped, 1);
    assert!(!body.has_surface());
    assert_eq!(
        log.borrow().made.len(),
        1,
        "no stray view in the main window"
    );
    // The pop-out window binds the body: exactly one new surface.
    body.bind(docked);
    repaint(&view, vcx);
    assert!(body.has_surface());
    assert_eq!(log.borrow().made.len(), 2);
    assert_eq!(log.borrow().dropped, 1);
}

#[gpui::test]
fn a_body_never_makes_or_moves_a_surface_in_a_window_it_was_not_made_in(cx: &mut TestAppContext) {
    let (_view, body, log, vcx) = setup(cx, true);
    let first = window_id(vcx);
    assert_eq!(body.owner(), Some(first));
    let bounds_before = log.borrow().bounds.len();
    // A second window draws a panel that shares the body.
    let shared = body.clone();
    let (other, ovcx) = vcx.add_window_view(|_, cx| {
        let mut p = PluginPanel::new("p:2".into(), "Board".into(), "Page".into(), cx);
        p.set_web(Some(shared), cx);
        p
    });
    ovcx.run_until_parked();
    repaint(&other, ovcx);
    assert_ne!(window_id(ovcx), first);
    assert_eq!(body.owner(), Some(first));
    assert_eq!(log.borrow().made.len(), 1);
    assert_eq!(log.borrow().bounds.len(), bounds_before);
}

#[gpui::test]
fn a_window_syncs_only_the_bodies_it_owns_or_docks(cx: &mut TestAppContext) {
    let (_view, body, log, vcx) = setup(cx, true);
    let mine = window_id(vcx);
    let (_, other_vcx) = vcx
        .add_window_view(|_, cx| PluginPanel::new("p:9".into(), "Other".into(), "Page".into(), cx));
    let theirs = window_id(other_vcx);
    assert_ne!(mine, theirs);
    assert!(body.is_visible());
    let n = log.borrow().visible.len();
    // Another window's render (nothing docked there, an overlay up) must not
    // touch this window's surface.
    body.sync_docked(theirs, false, true);
    assert!(body.is_visible());
    assert_eq!(log.borrow().visible.len(), n);
    // Its own window hides it when another panel is docked, shows it docked.
    body.sync_docked(mine, false, false);
    assert!(!body.is_visible());
    body.sync_docked(mine, true, false);
    assert!(body.is_visible());
    body.sync_docked(mine, true, true);
    assert!(!body.is_visible());
}

#[gpui::test]
fn a_locked_app_hides_the_surface_and_unlock_shows_it_again(cx: &mut TestAppContext) {
    let (_view, body, log, vcx) = setup(cx, true);
    let _ = vcx;
    assert!(body.is_visible());
    body.set_locked(true);
    assert!(!body.is_visible());
    assert_eq!(log.borrow().visible.last().copied(), Some(false));
    // A sync that says "shown, not covered" does not lift the lock.
    body.sync_docked(body.owner().unwrap(), true, false);
    assert!(!body.is_visible());
    body.set_locked(false);
    assert!(body.is_visible());
}

#[gpui::test]
fn navigate_loads_in_the_surface_and_keeps_the_page_for_a_later_one(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, true);
    body.navigate("https://example.org/two");
    assert_eq!(
        log.borrow().loads,
        vec!["https://example.org/two".to_owned()]
    );
    body.release();
    repaint(&view, vcx);
    assert_eq!(
        log.borrow().made.last().map(String::as_str),
        Some("https://example.org/two")
    );
}

#[gpui::test]
fn a_surface_that_cannot_be_made_is_not_retried_on_every_paint(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, false);
    repaint(&view, vcx);
    repaint(&view, vcx);
    assert!(!body.has_surface());
    assert_eq!(log.borrow().made.len(), 1);
}

/// Any `Popover` open in the window hides the page behind it, whatever view the
/// popover is in, and the page comes back when it closes (Escape, a press
/// outside or the trigger), with no callback from the popover's owner.
struct WithPopover {
    panel: Entity<PluginPanel>,
}

impl gpui::Render for WithPopover {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                components::popover::Popover::new("elsewhere")
                    .trigger(
                        gpui::div()
                            .debug_selector(|| "elsewhere-trigger".into())
                            .w(gpui::px(80.))
                            .h(gpui::px(32.))
                            .child("Open"),
                    )
                    .content(|_, _, _| gpui::div().w(gpui::px(60.)).h(gpui::px(40.)).child("Menu")),
            )
            .child(gpui::div().flex_1().child(self.panel.clone()))
    }
}

#[gpui::test]
fn any_open_popover_hides_the_page_and_closing_it_shows_it_again(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log = Rc::new(RefCell::new(Log::default()));
    let body = WebBody::new("https://example.org/", factory(&log, true));
    let (_, vcx) = cx.add_window_view({
        let body = body.clone();
        move |_, cx| {
            let panel = cx.new(|cx| {
                let mut p = PluginPanel::new("p:1".into(), "Board".into(), "Page".into(), cx);
                p.set_web(Some(body), cx);
                p
            });
            WithPopover { panel }
        }
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(body.is_visible(), "no popover open");

    let trigger = vcx.debug_bounds("elsewhere-trigger").expect("drawn");
    vcx.simulate_click(trigger.center(), Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert!(!body.is_visible(), "a popover is open");

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert!(body.is_visible(), "closed again");
}

fn chrome() -> Option<WindowChrome> {
    Some(WindowChrome {
        workspace: "Team".into(),
        lights: false,
    })
}

#[gpui::test]
fn a_failed_pop_out_lets_the_docked_page_paint_again(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, true);
    view.update(vcx, |p, cx| p.set_window_chrome(chrome(), cx));
    repaint(&view, vcx);
    assert!(!body.has_surface(), "held for the window that never binds");
    // The window failed to open: the panel goes back to the right column.
    view.update(vcx, |p, cx| p.set_window_chrome(None, cx));
    repaint(&view, vcx);
    assert!(body.has_surface(), "the docked page is made again");
    assert_eq!(log.borrow().made.len(), 2);
}

#[gpui::test]
fn a_covered_flag_does_not_survive_a_pop_out(cx: &mut TestAppContext) {
    let (view, body, _log, vcx) = setup(cx, true);
    body.set_covered(true);
    view.update(vcx, |p, cx| p.set_window_chrome(chrome(), cx));
    body.bind(window_id(vcx));
    repaint(&view, vcx);
    assert!(body.has_surface());
    assert!(body.is_visible(), "the old overlay no longer covers it");
}
