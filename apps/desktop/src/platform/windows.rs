//! Windows window tweaks.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowLongPtrW, WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

/// Makes a GPUI window ignore the mouse (`WS_EX_LAYERED | WS_EX_TRANSPARENT`)
/// and stay out of screen captures (`WDA_EXCLUDEFROMCAPTURE`). Windows
/// without a Win32 handle (tests) are left alone.
pub fn set_window_click_through(window: &gpui::Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut core::ffi::c_void);
    // SAFETY: the handle is the live window of a GPUI window, used on its own
    // thread; both calls take plain values.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            style | (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize,
        );
        // A layered window shows nothing until it has an opacity.
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        // Windows 10 2004 and later; older systems keep the window in the capture.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
}
