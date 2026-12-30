//! A part of a window drawn as another workspace's keeps that workspace where
//! its elements are drawn apart from their parents: floating over the window,
//! and a nested view that is drawn again alone.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use domain::ImageRef;
use futures::future::{BoxFuture, ready};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, Window, canvas, deferred, div, px,
};
use media::{ImageCache, ImageCaches, MediaError, MediaFetcher, image_cache};
use settings::WorkspaceKey;

struct Offline;

impl MediaFetcher for Offline {
    fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        Box::pin(ready(Err(MediaError::TooLarge)))
    }
}

/// The folder of the cache each phase resolved to, in order.
type Seen = Rc<RefCell<Vec<(&'static str, String)>>>;

fn note(seen: &Seen, phase: &'static str, window: &Window, cx: &App) {
    let id = window.window_handle().window_id();
    let folder = image_cache(Some(id), cx)
        .and_then(|c| Some(c.disk_dir().file_name()?.to_str()?.to_string()))
        .unwrap_or_default();
    seen.borrow_mut().push((phase, folder));
}

/// An element that looks for its pictures in prepaint and paint.
fn probe(seen: &Seen) -> AnyElement {
    let (before, after) = (seen.clone(), seen.clone());
    canvas(
        move |_, window, cx| note(&before, "prepaint", window, cx),
        move |_, _, window, cx| note(&after, "paint", window, cx),
    )
    .size(px(10.0))
    .into_any_element()
}

struct Nested {
    seen: Seen,
    floats: bool,
}

impl Render for Nested {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let probe = probe(&self.seen);
        div().size(px(20.0)).child(if self.floats {
            deferred(probe).into_any_element()
        } else {
            probe
        })
    }
}

/// Draws the nested view as workspace `pane`'s.
struct Pane {
    nested: Entity<Nested>,
    renders: Rc<Cell<usize>>,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let nested = self.nested.clone().into_any_element();
        div()
            .size_full()
            .child(media::scoped(WorkspaceKey::new("fake", "pane"), nested))
    }
}

struct Root(Entity<Pane>, Seen);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .child(probe(&self.1))
    }
}

struct Stage {
    /// What the pane's nested view saw, and what the window beside it did.
    pane: Seen,
    window: Seen,
    nested: Entity<Nested>,
    renders: Rc<Cell<usize>>,
}

/// A window bound to workspace `window` with a pane of workspace `pane`.
fn stage(cx: &mut TestAppContext, floats: bool) -> Stage {
    let (pane, window) = (Seen::default(), Seen::default());
    let renders = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let mut caches = ImageCaches::new(1 << 20);
        for id in ["window", "pane"] {
            let cache = ImageCache::new(Arc::new(Offline), id.into(), 1 << 20);
            caches.insert(WorkspaceKey::new("fake", id), cache);
        }
        caches.set_active(Some(WorkspaceKey::new("fake", "window")));
        cx.set_global(caches);
    });
    let nested = cx.new(|_| Nested {
        seen: pane.clone(),
        floats,
    });
    let handle = cx.add_window({
        let (nested, renders, window) = (nested.clone(), renders.clone(), window.clone());
        move |_, cx| Root(cx.new(|_| Pane { nested, renders }), window)
    });
    let id = handle.window_id();
    cx.update(|cx| {
        let key = WorkspaceKey::new("fake", "window");
        cx.global_mut::<ImageCaches>().bind_window(id, key);
    });
    cx.run_until_parked();
    pane.borrow_mut().clear();
    window.borrow_mut().clear();
    handle
        .update(cx, |_, window, _| window.refresh())
        .expect("the window is open");
    cx.run_until_parked();
    Stage {
        pane,
        window,
        nested,
        renders,
    }
}

#[track_caller]
fn assert_all(seen: &Seen, workspace: &str) {
    let seen = seen.borrow();
    for phase in ["prepaint", "paint"] {
        assert!(
            seen.iter().any(|(p, _)| *p == phase),
            "no {phase}: {seen:?}"
        );
    }
    assert!(seen.iter().all(|(_, w)| w == workspace), "{seen:?}");
}

#[gpui::test]
fn what_floats_over_the_window_keeps_its_workspace(cx: &mut TestAppContext) {
    let s = stage(cx, true);
    assert_all(&s.pane, "pane");
    assert_all(&s.window, "window");
}

#[gpui::test]
fn a_nested_view_drawn_again_alone_keeps_its_workspace(cx: &mut TestAppContext) {
    for floats in [false, true] {
        let s = stage(cx, floats);
        s.pane.borrow_mut().clear();
        let renders = s.renders.get();
        s.nested.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(s.renders.get(), renders, "the view around it is not run");
        assert_all(&s.pane, "pane");
    }
}
