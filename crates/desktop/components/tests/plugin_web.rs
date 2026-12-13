//! A plugin panel whose body is a web page: the surface is made on the first
//! paint at the body's bounds, hidden while covered, not shown or behind the
//! header menu, and dropped on release or when the view moves to a window.

use std::cell::RefCell;
use std::rc::Rc;

use components::PluginPanel;
use components::plugin_panel::WindowChrome;
use components::plugin_web::{WebBody, WebFactory, WebSurface};
use gpui::{Bounds, Entity, Pixels, TestAppContext, VisualTestContext};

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

#[gpui::test]
fn moving_to_a_window_drops_the_surface(cx: &mut TestAppContext) {
    let (view, body, log, vcx) = setup(cx, true);
    view.update(vcx, |p, cx| {
        p.set_window_chrome(
            Some(WindowChrome {
                workspace: "Team".into(),
                lights: false,
            }),
            cx,
        )
    });
    // The window change released the surface; the repaint made a new one.
    vcx.run_until_parked();
    assert_eq!(log.borrow().dropped, 1);
    assert!(body.has_surface());
    assert_eq!(log.borrow().made.len(), 2);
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
