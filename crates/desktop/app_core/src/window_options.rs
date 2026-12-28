//! Options of every app window, with the minimum size that keeps its controls
//! reachable (layout tokens in `themes::metrics`).

use std::sync::{Arc, RwLock};

use gpui::{Bounds, Pixels, WindowBounds, WindowOptions, size};
use themes::metrics as m;

/// The icon every new window gets (the App icon setting). Only X11 reads it,
/// as `_NET_WM_ICON` at creation; Windows sets its icons on the HWND and
/// macOS has a Dock icon, so there it stays unused.
static WINDOW_ICON: RwLock<Option<Arc<image::RgbaImage>>> = RwLock::new(None);

/// Sets (or clears) the icon of windows opened from now on.
pub fn set_window_icon(icon: Option<Arc<image::RgbaImage>>) {
    *WINDOW_ICON.write().unwrap_or_else(|e| e.into_inner()) = icon;
}

fn window_icon() -> Option<Arc<image::RgbaImage>> {
    WINDOW_ICON
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn base(bounds: Bounds<Pixels>, min: gpui::Size<Pixels>, strip: Pixels) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(min),
        titlebar: crate::titlebar::options(strip),
        icon: window_icon(),
        ..Default::default()
    }
}

/// The main window.
pub fn main(bounds: Bounds<Pixels>) -> WindowOptions {
    main_on(bounds, None)
}

/// The main window on a given display (`bounds` are relative to it); the
/// primary display when `None`.
pub fn main_on(bounds: Bounds<Pixels>, display: Option<gpui::DisplayId>) -> WindowOptions {
    WindowOptions {
        display_id: display,
        ..base(
            bounds,
            size(m::LAYOUT_WINDOW_MIN_WIDTH, m::LAYOUT_WINDOW_MIN_HEIGHT),
            m::layout_titlebar(),
        )
    }
}

/// The add-workspace sign-in window.
pub fn sign_in(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(m::LAYOUT_SIGN_IN_MIN_WIDTH, m::LAYOUT_SIGN_IN_MIN_HEIGHT),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// The add-workspace window while it shows the first-run screens: they are laid
/// out for the main window, so it keeps that window's minimum size.
pub fn sign_in_welcome(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(m::LAYOUT_WINDOW_MIN_WIDTH, m::LAYOUT_WINDOW_MIN_HEIGHT),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// The About window.
pub fn about(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_ABOUT_MIN_WIDTH,
            m::LAYOUT_WINDOW_ABOUT_MIN_HEIGHT,
        ),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// The media viewer; the header strip is the viewer header's height so the
/// traffic lights centre in it.
pub fn media_viewer(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_MEDIA_MIN_WIDTH,
            m::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT,
        ),
        m::LAYOUT_MEDIA_VIEWER_HEADER,
    )
}

/// The code viewer; the header strip is the titlebar's height so the traffic
/// lights centre in it.
pub fn code_viewer(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_MEDIA_MIN_WIDTH,
            m::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT,
        ),
        m::layout_titlebar(),
    )
}

/// The list viewer: the code viewer's window.
pub fn list_viewer(bounds: Bounds<Pixels>) -> WindowOptions {
    code_viewer(bounds)
}

/// The canvas viewer: the code viewer's window.
pub fn canvas_viewer(bounds: Bounds<Pixels>) -> WindowOptions {
    code_viewer(bounds)
}

/// The agent audit log window.
pub fn audit_log(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_AUDIT_MIN_WIDTH,
            m::LAYOUT_WINDOW_AUDIT_MIN_HEIGHT,
        ),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// The Ask window.
pub fn ask(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_ASK_MIN_WIDTH,
            m::LAYOUT_WINDOW_ASK_MIN_HEIGHT,
        ),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// A pop-out window. `thread` windows have the taller header strip; a
/// conversation's titlebar is its conversation header (`LAYOUT_HEADER` tall),
/// so the traffic lights centre in that.
pub fn popout(bounds: Bounds<Pixels>, thread: bool) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_POPOUT_MIN_WIDTH,
            m::LAYOUT_WINDOW_POPOUT_MIN_HEIGHT,
        ),
        if thread {
            m::LAYOUT_POPOUT_HEADER
        } else {
            m::LAYOUT_HEADER
        },
    )
}

/// A plugin's view in a window of its own; the header strip is the panel
/// header's height so the traffic lights centre in it.
pub fn plugin(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_POPOUT_MIN_WIDTH,
            m::LAYOUT_WINDOW_POPOUT_MIN_HEIGHT,
        ),
        m::LAYOUT_HEADER,
    )
}

/// The call window that shows a native call's video.
pub fn call(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_CALL_WINDOW_MIN_WIDTH,
            m::LAYOUT_CALL_WINDOW_MIN_HEIGHT,
        ),
        crate::titlebar::MAC_TOP_INSET,
    )
}

/// The mini call window: small, fixed size and without the traffic lights;
/// its stage drags it. The call manager floats it above other apps.
pub fn call_mini(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        icon: window_icon(),
        ..Default::default()
    }
}

/// The Settings window; the header strip is the Settings header's height so
/// the traffic lights centre in it.
pub fn settings(bounds: Bounds<Pixels>) -> WindowOptions {
    base(
        bounds,
        size(
            m::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH,
            m::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT,
        ),
        m::LAYOUT_SETTINGS_HEADER,
    )
}

/// The region selection overlay: a borderless, transparent pop-up over one
/// display (`bounds` relative to it); the call manager floats it on top.
pub fn region_overlay(bounds: Bounds<Pixels>, display: gpui::DisplayId) -> WindowOptions {
    pop_up(bounds, display, true)
}

/// The border around a shared region: like the overlay, but never focused.
pub fn region_border(bounds: Bounds<Pixels>, display: gpui::DisplayId) -> WindowOptions {
    pop_up(bounds, display, false)
}

/// On macOS GPUI turns `titlebar: None` into a titled window with rounded
/// corners and a shadow, so the call manager also strips the frame
/// (`platform::set_window_frameless`) once the window is open.
fn pop_up(bounds: Bounds<Pixels>, display: gpui::DisplayId, focus: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: Some(display),
        titlebar: None,
        kind: gpui::WindowKind::PopUp,
        focus,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}
