//! A part of a window that shows another workspace than the window does: its
//! images load from that workspace's cache, never through the window's.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, WindowId,
};
use settings::WorkspaceKey;

use crate::caches::ImageCaches;

/// Draws `child` as workspace `workspace`'s.
pub fn scoped(workspace: WorkspaceKey, child: AnyElement) -> Scoped {
    Scoped { workspace, child }
}

/// See [`scoped`].
pub struct Scoped {
    workspace: WorkspaceKey,
    child: AnyElement,
}

type Previous = Option<(WindowId, WorkspaceKey)>;

impl Scoped {
    /// Runs `f` with images resolving to this workspace.
    fn within<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let scope = (window.window_handle().window_id(), self.workspace.clone());
        let previous: Option<Previous> = cx
            .has_global::<ImageCaches>()
            .then(|| std::mem::replace(&mut cx.global_mut::<ImageCaches>().scope, Some(scope)));
        let out = f(&mut self.child, window, cx);
        if let Some(previous) = previous
            && cx.has_global::<ImageCaches>()
        {
            cx.global_mut::<ImageCaches>().scope = previous;
        }
        out
    }
}

impl IntoElement for Scoped {
    type Element = Self;

    fn into_element(self) -> Self {
        self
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
