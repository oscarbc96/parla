//! Main windows beyond the first (board MultiWindow): `workspace::NewWindow`
//! and "Open Workspace in New Window". Each main window shows one workspace
//! and switches on its own; the first window keeps the saved size and
//! position (`window_state`), later ones cascade from the window in front.

use gpui::{App, AppContext as _, Bounds, Pixels, WindowHandle, point, size};
use settings::WorkspaceKey;
use themes::metrics as m;

use crate::root_view::RootView;
use crate::workspaces::WorkspacesHandle;

/// How far a new main window sits from the one in front, down and right.
const CASCADE: Pixels = m::SPACE_9;

/// Opens a main window on `workspace`; `None` (New Window) picks the first
/// workspace no window shows, else the active one. A workspace another main
/// window shows already brings that window forward instead.
pub fn open_new(workspace: Option<WorkspaceKey>, cx: &mut App) -> Option<WindowHandle<RootView>> {
    let w = cx.try_global::<WorkspacesHandle>()?.0.clone();
    let (registry, ws, open) = {
        let r = w.read(cx);
        let ws = workspace
            .clone()
            .or_else(|| r.next_unshown())
            .or_else(|| r.active().cloned());
        let open = workspace.as_ref().and_then(|k| r.window_showing(k));
        (r.registry().clone(), ws, open)
    };
    if let Some(h) = open {
        let _ = h.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return h.downcast::<RootView>();
    }
    let bounds = cascade(cx);
    let opened = cx
        .open_window(
            crate::window_options::main_on(bounds, None),
            |window, cx| cx.new(|cx| RootView::with_workspaces_on(&registry, w, ws, window, cx)),
        )
        .inspect_err(|e| crate::log::error(&format!("failed to open window: {e}")))
        .ok()?;
    cx.activate(true);
    Some(opened)
}

/// The window in front's bounds moved down and right, else the default size
/// centred.
fn cascade(cx: &mut App) -> Bounds<Pixels> {
    let front = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).front_window());
    let from = front.and_then(|h| h.update(cx, |_, window, _| window.bounds()).ok());
    match from {
        Some(b) => Bounds {
            origin: point(b.origin.x + CASCADE, b.origin.y + CASCADE),
            size: b.size,
        },
        None => Bounds::centered(
            None,
            size(m::LAYOUT_WINDOW_WIDTH, m::LAYOUT_WINDOW_HEIGHT),
            cx,
        ),
    }
}

/// The `index`th workspace (account order), for the Window menu's submenu.
pub fn open_index(index: usize, cx: &mut App) {
    let key = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).accounts().get(index).map(|a| a.key.clone()));
    if let Some(k) = key {
        open_new(Some(k), cx);
    }
}
