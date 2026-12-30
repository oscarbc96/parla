//! A part of a window that shows another workspace than the window does: its
//! images load from that workspace's cache, never through the window's.

use std::any::Any;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Window,
};
use settings::WorkspaceKey;

use crate::caches::ImageCaches;

/// Draws `child` as workspace `workspace`'s, with what it floats over the
/// window and the views in it that are drawn again on their own.
pub fn scoped(workspace: WorkspaceKey, child: AnyElement) -> Scoped {
    Scoped {
        workspace: Rc::new(workspace),
        child,
    }
}

/// See [`scoped`].
pub struct Scoped {
    /// A [`WorkspaceKey`], as the window's draw scope holds it.
    workspace: Rc<dyn Any>,
    child: AnyElement,
}

impl Scoped {
    /// Runs `f` with images resolving to this workspace.
    fn within<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let id = window.window_handle().window_id();
        if cx
            .try_global::<ImageCaches>()
            .is_some_and(|caches| !caches.has_scope(id))
        {
            cx.global_mut::<ImageCaches>()
                .add_scope(id, window.draw_scope());
        }
        let previous = window.draw_scope().replace(Some(self.workspace.clone()));
        let out = f(&mut self.child, window, cx);
        window.draw_scope().replace(previous);
        out
    }
}

impl Element for Scoped {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.within(window, cx, |child, window, cx| {
            child.request_layout(window, cx)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.within(window, cx, |child, window, cx| {
            child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.within(window, cx, |child, window, cx| child.paint(window, cx));
    }
}
