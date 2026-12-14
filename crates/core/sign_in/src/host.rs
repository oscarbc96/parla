//! What a sign-in may ask of the host that shows it, without naming the UI
//! toolkit: a window to attach a view to, the active language and a way to
//! open a link. The host builds one from its window and app context for each
//! call; a provider takes what it needs synchronously (the future it returns
//! must not hold the host).

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use raw_window_handle::HasWindowHandle;

/// Work the host drives on its own thread: dropping it cancels the work.
pub type HostTask<T> = Pin<Box<dyn Future<Output = T>>>;

/// Aborts a spawned task when dropped, so a [`HostTask`] that is dropped (a
/// cancelled sign-in) stops the work it started and frees what it holds.
#[cfg(feature = "tokio")]
pub struct AbortOnDrop<T>(pub tokio::task::JoinHandle<T>);

#[cfg(feature = "tokio")]
impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A ready [`HostTask`].
pub fn ready<T: 'static>(value: T) -> HostTask<T> {
    Box::pin(std::future::ready(value))
}

/// A rectangle in window coordinates (logical pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A host window a provider can attach a native view to.
pub trait HostWindow: HasWindowHandle {
    /// The drawable size in logical pixels: (width, height).
    fn size(&self) -> (f32, f32);
}

/// The active interface language.
pub trait LocalizerSource {
    fn localizer(&self) -> Arc<i18n::Localizer>;
}

/// Everything a sign-in call may use from the host.
pub trait SignInHost: LocalizerSource {
    fn window(&self) -> &dyn HostWindow;
    /// Opens `url` in the user's browser. Owned, so a future can keep it.
    fn url_opener(&self) -> Rc<dyn Fn(&str)>;
}

/// Where a provider window starts below the host's top inset, in the height of
/// the browser bar kept above it (lock, waiting state, private-window chip and
/// Cancel). The UI layer checks this against its layout metric.
pub const OVERLAY_BAR_HEIGHT: f32 = 40.0;

/// Where a provider window starts, in window coordinates: below the host's
/// top inset (for example a transparent titlebar strip) and the browser bar.
pub fn overlay_top(top_inset: f32) -> f32 {
    top_inset.max(0.0) + OVERLAY_BAR_HEIGHT
}

/// The bounds of a provider window: right of the side panel, below the header
/// and the bar, above the note, filling the rest of a window of `size`.
pub fn overlay_bounds(size: (f32, f32), top_inset: f32, insets: crate::SignInInsets) -> Rect {
    let x = insets.left.max(0.0);
    let y = overlay_top(top_inset) + insets.top.max(0.0);
    let bottom = insets.bottom.max(0.0);
    Rect {
        x,
        y,
        w: (size.0 - x).max(0.0),
        h: (size.1 - y - bottom).max(0.0),
    }
}
