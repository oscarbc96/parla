//! Opening a window: `App::open_window` returns a task, so what needs the
//! window's handle (a registry entry, a subscription on its root view) runs
//! when the window exists.

use gpui::{App, Entity, Render, Window, WindowHandle, WindowOptions};

/// Opens a window over the root view `build` makes, then calls `then` with its
/// handle (`None` when the window could not open) on the main thread, in the
/// first turn after the request. Callers that must not open a second window
/// meanwhile keep a "pending" flag until `then` runs.
pub fn open_then<V: Render + 'static>(
    cx: &mut App,
    options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    then: impl FnOnce(Option<WindowHandle<V>>, &mut App) + 'static,
) {
    let opening = cx.open_window(options, build);
    cx.spawn(async move |cx| {
        let handle = opening.await.ok();
        cx.update(|cx| then(handle, cx));
    })
    .detach();
}
