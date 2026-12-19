//! Opening a window: `App::open_window` returns a task, so what needs the
//! window's handle (a registry entry, a subscription on its root view) runs
//! when the window exists.

use gpui::{App, Entity, Global, Render, Window, WindowHandle, WindowOptions};

/// What runs on the main thread each time a window opened by [`open_then`]
/// exists, before its callback (the host uses it to give the window its icon).
struct OpenedHook(fn(&mut App));

impl Global for OpenedHook {}

/// Registers `hook` to run when a window opened through [`open_then`] exists.
pub fn set_opened_hook(cx: &mut App, hook: fn(&mut App)) {
    cx.set_global(OpenedHook(hook));
}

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
        cx.update(|cx| {
            if let Some(hook) = cx.try_global::<OpenedHook>().map(|h| h.0) {
                hook(cx);
            }
            then(handle, cx);
        });
    })
    .detach();
}

/// The "a window is opening" state of one single-instance window. `begin`
/// hands out an id for the request; `finish(id)` says whether the window that
/// just appeared is still wanted. A `cancel` (the window was closed, or its
/// subject went away, while it opened) makes `finish` false, so the late
/// window is removed, and lets a new request start right away.
#[derive(Default)]
pub struct Opening {
    next: u64,
    current: Option<u64>,
}

impl Opening {
    /// A window is on its way and still wanted.
    pub fn busy(&self) -> bool {
        self.current.is_some()
    }

    /// Starts a request; the id goes to `finish`.
    pub fn begin(&mut self) -> u64 {
        self.next += 1;
        self.current = Some(self.next);
        self.next
    }

    /// Drops the request in flight (a later `finish` of it is false).
    pub fn cancel(&mut self) {
        self.current = None;
    }

    /// Ends request `id`: true when it was not cancelled or replaced.
    pub fn finish(&mut self, id: u64) -> bool {
        if self.current == Some(id) {
            self.current = None;
            true
        } else {
            false
        }
    }
}
