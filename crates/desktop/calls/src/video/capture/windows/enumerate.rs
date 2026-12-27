//! The displays and windows a share can show.

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

use super::super::{DisplayInfo, ShareableContent, WindowInfo};
use crate::video::VideoError;

/// A monitor handle as the id the picker and GPUI's `DisplayId` use.
pub(super) fn monitor_id(monitor: HMONITOR) -> u32 {
    monitor.0 as usize as u32
}

pub(super) fn monitor_from_id(id: u32) -> HMONITOR {
    HMONITOR(id as i32 as isize as *mut c_void)
}

pub(super) fn window_from_id(id: u32) -> HWND {
    HWND(id as i32 as isize as *mut c_void)
}

/// The primary monitor (the one with the taskbar).
pub fn primary_display_id() -> u32 {
    // SAFETY: a plain query; the origin belongs to the primary monitor.
    monitor_id(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

/// A monitor's rectangle in physical pixels; `None` for a handle that is
/// gone.
pub(super) fn monitor_pixels(monitor: HMONITOR) -> Option<(u32, u32)> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized, writable MONITORINFO.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let r = info.rcMonitor;
    Some((
        (r.right - r.left).max(0) as u32,
        (r.bottom - r.top).max(0) as u32,
    ))
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    out: LPARAM,
) -> BOOL {
    // SAFETY: `out` is the `&mut Vec` passed to `EnumDisplayMonitors` below.
    let displays = unsafe { &mut *(out.0 as *mut Vec<DisplayInfo>) };
    if let Some((width, height)) = monitor_pixels(monitor) {
        displays.push(DisplayInfo {
            id: monitor_id(monitor),
            width,
            height,
        });
    }
    BOOL::from(true)
}

fn displays() -> Vec<DisplayInfo> {
    let mut displays: Vec<DisplayInfo> = Vec::new();
    // SAFETY: the callback only runs during this call and `displays`
    // outlives it.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut displays as *mut Vec<DisplayInfo> as isize),
        )
    };
    displays
}

/// The process image's file stem ("chrome" for `C:\...\chrome.exe`).
fn app_name(pid: u32) -> String {
    // SAFETY: a query-only handle, closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return String::new();
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` UTF-16 units; the handle is live.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    // SAFETY: the handle came from `OpenProcess` above.
    let _ = unsafe { CloseHandle(process) };
    if !ok {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(super) fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: a u32 out value of the size DWM expects.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok();
    ok && cloaked != 0
}

fn title(hwnd: HWND) -> String {
    // SAFETY: plain queries on a window handle; the buffer is sized by the
    // reported length.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    // SAFETY: `buf` holds `len + 1` units, the most the call writes.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..copied.min(buf.len())])
}

/// One window as the picker lists it; `None` for what should not be shared
/// (hidden, minimised, cloaked, tool windows, untitled, empty).
fn window_info(hwnd: HWND) -> Option<WindowInfo> {
    // SAFETY: plain queries on a window handle.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_cloaked(hwnd) {
            return None;
        }
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
    }
    let title = title(hwnd);
    if title.is_empty() {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: a writable RECT.
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    // SAFETY: a plain query; 0 for a bad handle.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let points = |px: i32| (f64::from(px.max(0)) * 96.0 / f64::from(dpi)).round() as u32;
    let (width, height) = (
        points(rect.right - rect.left),
        points(rect.bottom - rect.top),
    );
    if width == 0 || height == 0 {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: a writable u32.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    Some(WindowInfo {
        id: hwnd.0 as usize as u32,
        title,
        app_name: app_name(pid),
        bundle_id: String::new(),
        pid: pid as i32,
        width,
        height,
    })
}

/// The process id of the window `hwnd`, `None` when it is gone.
pub(super) fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: a writable u32.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

unsafe extern "system" fn collect_window(hwnd: HWND, out: LPARAM) -> BOOL {
    // SAFETY: `out` is the `&mut Vec` passed to `EnumWindows` below.
    let windows = unsafe { &mut *(out.0 as *mut Vec<WindowInfo>) };
    windows.extend(window_info(hwnd));
    BOOL::from(true)
}

fn summarise(include_own: bool) -> ShareableContent {
    let mut windows: Vec<WindowInfo> = Vec::new();
    // SAFETY: the callback only runs during this call and `windows`
    // outlives it.
    let _ = unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM(&mut windows as *mut Vec<WindowInfo> as isize),
        )
    };
    let own = std::process::id() as i32;
    windows.retain(|w| include_own || w.pid != own);
    ShareableContent {
        displays: displays(),
        windows,
    }
}

/// Displays and windows that can be shared. The lists are built on a
/// thread of their own: looking up every window's process is slow enough to
/// keep off the caller.
pub async fn shareable_content(include_own: bool) -> Result<ShareableContent, VideoError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("parla-screen-list".into())
        .spawn(move || {
            let _ = tx.send(summarise(include_own));
        })
        .map_err(|e| VideoError::Thread(e.to_string()))?;
    rx.await
        .map_err(|_| VideoError::Source("shareable content never arrived".into()))
}
