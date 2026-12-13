//! Windows window tweaks.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, GWL_EXSTYLE, GetSystemMetrics, GetWindowLongPtrW, HICON,
    ICON_BIG, ICON_SMALL, IMAGE_FLAGS, LWA_ALPHA, SM_CXICON, SM_CXSMICON, SendMessageW,
    SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongPtrW,
    WDA_EXCLUDEFROMCAPTURE, WM_SETICON, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

/// The icon pair of the App icon setting as raw `HICON` values (the title
/// bar's small icon and the taskbar's big one); 0 is none.
static ICONS: std::sync::Mutex<(isize, isize)> = std::sync::Mutex::new((0, 0));

/// A PNG of `img`, the icon format `CreateIconFromResourceEx` reads (Vista+).
fn png(img: &image::RgbaImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.width(), img.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .ok()?
        .write_image_data(img.as_raw())
        .ok()?;
    Some(out)
}

fn make_icon(img: &image::RgbaImage) -> Option<HICON> {
    let bytes = png(img)?;
    let side = img.width() as i32;
    // SAFETY: `bytes` is a complete PNG icon image that outlives the call.
    unsafe { CreateIconFromResourceEx(&bytes, true, 0x0003_0000, side, side, IMAGE_FLAGS(0)).ok() }
}

/// Builds the icons of `variant` at the system's small and large icon sizes
/// (they follow the system DPI) and keeps them for [`apply_window_icon`]. The
/// previous pair waits in `OLD` for [`release_old_window_icons`]. False when
/// an icon could not be built (nothing changes).
pub fn set_window_icons(
    variant: &crate::app_icon::IconVariant,
    render: fn(&crate::app_icon::IconVariant, u32) -> image::RgbaImage,
) -> bool {
    // SAFETY: plain metric queries.
    let (small, big) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CXICON)) };
    let Some(small) = make_icon(&render(variant, small.max(16) as u32)) else {
        return false;
    };
    let Some(big) = make_icon(&render(variant, big.max(32) as u32)) else {
        // SAFETY: an icon made just above and not shared.
        unsafe {
            let _ = DestroyIcon(small);
        }
        return false;
    };
    let old = std::mem::replace(
        &mut *ICONS.lock().unwrap_or_else(|e| e.into_inner()),
        (small.0 as isize, big.0 as isize),
    );
    if old != (0, 0) {
        OLD.lock().unwrap_or_else(|e| e.into_inner()).push(old);
    }
    true
}

/// Icon pairs replaced but not yet destroyed (destroyed on the next apply).
static OLD: std::sync::Mutex<Vec<(isize, isize)>> = std::sync::Mutex::new(Vec::new());

/// Sets the current icon pair on `window` (WM_SETICON).
pub fn apply_window_icon(window: &gpui::Window) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    let (small, big) = *ICONS.lock().unwrap_or_else(|e| e.into_inner());
    if small == 0 || big == 0 {
        return;
    }
    // SAFETY: a live window of this thread and icons this module created.
    unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(big)),
        );
    }
}

/// Destroys the icon pairs [`set_window_icons`] replaced. Call it after every
/// open window got the new pair from [`apply_window_icon`].
pub fn release_old_window_icons() {
    for (s, b) in OLD.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
        // SAFETY: icons this module created and no window shows any more.
        unsafe {
            let _ = DestroyIcon(HICON(s as *mut core::ffi::c_void));
            let _ = DestroyIcon(HICON(b as *mut core::ffi::c_void));
        }
    }
}

fn hwnd(window: &gpui::Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return None;
    };
    Some(HWND(h.hwnd.get() as *mut core::ffi::c_void))
}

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
