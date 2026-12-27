//! Dock badge through `NSDockTile`.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWorkspace};
use objc2_foundation::NSString;

/// True when the main bundle has an identifier (a real `.app`).
pub fn is_bundled() -> bool {
    objc2_foundation::NSBundle::mainBundle()
        .bundleIdentifier()
        .is_some()
}

/// Maps a `UNAuthorizationStatus` to the app's three-way permission. The
/// provisional and ephemeral grants can post notifications, so they count as
/// allowed.
#[cfg(target_os = "macos")]
fn permission_from_status(
    status: objc2_user_notifications::UNAuthorizationStatus,
) -> super::NotificationPermission {
    use super::NotificationPermission;
    use objc2_user_notifications::UNAuthorizationStatus;
    if status == UNAuthorizationStatus::Authorized
        || status == UNAuthorizationStatus::Provisional
        || status == UNAuthorizationStatus::Ephemeral
    {
        NotificationPermission::Allowed
    } else if status == UNAuthorizationStatus::Denied {
        NotificationPermission::Denied
    } else {
        NotificationPermission::Undetermined
    }
}

/// Asks for permission and then reads the resulting setting. The completion
/// handlers run on arbitrary threads, so the answer travels to the app through
/// the channel. Outside an app bundle this does nothing: UserNotifications
/// aborts there.
#[cfg(target_os = "macos")]
pub fn request_notification_permission(
    tx: futures::channel::mpsc::UnboundedSender<super::NotificationPermission>,
) {
    use core::ptr::NonNull;
    use objc2::runtime::Bool;
    use objc2_foundation::NSError;
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNNotificationSettings, UNUserNotificationCenter,
    };

    if !is_bundled() {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let requested = block2::RcBlock::new(move |_granted: Bool, _error: *mut NSError| {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let tx = tx.clone();
        let answered = block2::RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the system hands us a live settings object for the
            // duration of the callback.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            let _ = tx.unbounded_send(permission_from_status(status));
        });
        center.getNotificationSettingsWithCompletionHandler(&answered);
    });
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &requested,
    );
}

/// Opens System Settings at Parla's own notification pane.
#[cfg(target_os = "macos")]
pub fn open_notification_settings() {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    let Some(url) = NSURL::URLWithString(&NSString::from_str(
        "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=com.justparla.parla",
    )) else {
        return;
    };
    NSWorkspace::sharedWorkspace().openURL(&url);
}

/// The main bundle's identifier, when Parla runs from an app bundle.
pub fn bundle_identifier() -> Option<String> {
    objc2_foundation::NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|id| id.to_string())
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    // Deprecated in favour of an NSWorkspace call that asks the user first,
    // but still the one that sets a custom scheme's handler quietly when the
    // user flips the switch. CFStringRef arguments: NSString is toll-free
    // bridged.
    fn LSCopyDefaultHandlerForURLScheme(scheme: *const std::ffi::c_void) -> *mut NSString;
    fn LSSetDefaultHandlerForURLScheme(
        scheme: *const std::ffi::c_void,
        handler: *const std::ffi::c_void,
    ) -> i32;
}

/// Launch Services: the default app of a URL scheme, by bundle id.
pub struct MacSchemeHandlers;

impl crate::link_handler::SchemeHandlers for MacSchemeHandlers {
    fn handler(&self, scheme: &str) -> anyhow::Result<Option<String>> {
        let scheme = NSString::from_str(scheme);
        // SAFETY: a valid CFString in; the result follows the Copy rule (+1),
        // so `from_raw` takes that reference over.
        let id = unsafe {
            objc2::rc::Retained::from_raw(LSCopyDefaultHandlerForURLScheme(
                objc2::rc::Retained::as_ptr(&scheme).cast(),
            ))
        };
        Ok(id.map(|id| id.to_string()))
    }

    fn set_handler(&self, scheme: &str, app: &str) -> anyhow::Result<()> {
        let scheme = NSString::from_str(scheme);
        let app = NSString::from_str(app);
        // SAFETY: two valid CFStrings that outlive the call.
        let status = unsafe {
            LSSetDefaultHandlerForURLScheme(
                objc2::rc::Retained::as_ptr(&scheme).cast(),
                objc2::rc::Retained::as_ptr(&app).cast(),
            )
        };
        anyhow::ensure!(status == 0, "ls_set_default_handler_{status}");
        Ok(())
    }

    fn open_with(&self, url: &str, app: &str) -> anyhow::Result<()> {
        let mut child = std::process::Command::new("/usr/bin/open")
            .arg("-b")
            .arg(app)
            .arg(url)
            .spawn()?;
        // Reaped off the main thread; `open` returns once the app has the URL.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use objc2_user_notifications::UNAuthorizationStatus;

    use super::*;
    use crate::platform::NotificationPermission;

    #[test]
    fn authorization_statuses_map_to_the_three_way_permission() {
        assert_eq!(
            permission_from_status(UNAuthorizationStatus::Authorized),
            NotificationPermission::Allowed
        );
        assert_eq!(
            permission_from_status(UNAuthorizationStatus::Provisional),
            NotificationPermission::Allowed
        );
        assert_eq!(
            permission_from_status(UNAuthorizationStatus::Ephemeral),
            NotificationPermission::Allowed
        );
        assert_eq!(
            permission_from_status(UNAuthorizationStatus::Denied),
            NotificationPermission::Denied
        );
        assert_eq!(
            permission_from_status(UNAuthorizationStatus::NotDetermined),
            NotificationPermission::Undetermined
        );
    }
}

pub fn set_badge(count: Option<u32>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let label = count.map(|n| NSString::from_str(&n.to_string()));
    NSApplication::sharedApplication(mtm)
        .dockTile()
        .setBadgeLabel(label.as_deref());
}

/// What the Dock icon shows: the base icon (`None`: the bundle's own, which
/// follows the system appearance; `Some`: the chosen style's SVG) and whether
/// the paused badge is drawn over it. The single source of truth, so a style
/// change while paused keeps the badge and the badge draws over the chosen icon.
#[derive(Clone, PartialEq, Default)]
struct DockIconState {
    base_svg: Option<String>,
    paused: bool,
}

static DOCK_ICON: std::sync::Mutex<Option<DockIconState>> = std::sync::Mutex::new(None);

/// The paused badge's diameter as a share of the icon's width.
const PAUSED_BADGE_SHARE: f64 = 0.36;

/// Sets the base Dock icon: `svg` is the style's artwork, `None` the bundle
/// icon (style Auto). The icon is drawn from the SVG by AppKit; if AppKit
/// cannot read it the bundle icon stays.
pub fn set_app_icon(_style: settings::AppIconStyle, svg: Option<String>) {
    update_dock_icon(|s| s.base_svg = svg);
}

/// Draws the paused badge over the dock icon: a grey disc (the system grey,
/// like the system's own badge colours) with a white crescent moon, top
/// right where the count badge sits. `NSDockTile`'s badge is a red label
/// only, so the badge is drawn into the application icon image; `false`
/// removes it.
pub fn set_paused_badge(paused: bool) {
    update_dock_icon(|s| s.paused = paused);
}

/// Draws the paused badge again over the bundle icon as it looks now. The badge
/// is baked into an image of the bundle icon, which follows the system
/// appearance on its own; after an appearance flip or a Dock policy change the
/// baked copy is stale. A no-op unless the badge is up over the bundle icon.
pub fn refresh_dock_icon() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let state = DOCK_ICON.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(state) = state.filter(|s| s.paused && s.base_svg.is_none()) {
        apply_dock_icon(mtm, &state);
    }
}

fn update_dock_icon(change: impl FnOnce(&mut DockIconState)) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let mut guard = DOCK_ICON.lock().unwrap_or_else(|e| e.into_inner());
    let before = guard.clone();
    let mut state = before.clone().unwrap_or_default();
    change(&mut state);
    if before.as_ref() == Some(&state) || (before.is_none() && state == DockIconState::default()) {
        *guard = Some(state);
        return;
    }
    *guard = Some(state.clone());
    drop(guard);
    apply_dock_icon(mtm, &state);
}

fn apply_dock_icon(mtm: MainThreadMarker, state: &DockIconState) {
    use objc2::AnyThread as _;
    use objc2::runtime::Bool;
    use objc2_app_kit::{NSBezierPath, NSColor, NSImage};
    use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};

    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: AppKit documents `nil` as "restore the bundle's icon".
    unsafe { app.setApplicationIconImage(None) };
    let chosen = state.base_svg.as_ref().and_then(|svg| {
        let data = NSData::with_bytes(svg.as_bytes());
        NSImage::initWithData(NSImage::alloc(), &data)
    });
    if !state.paused {
        if let Some(icon) = chosen {
            // SAFETY: a valid image, set on the main thread.
            unsafe { app.setApplicationIconImage(Some(&icon)) };
        }
        return;
    }
    // The base icon: the chosen one, else the bundle's, read after the reset
    // so it is never a badged copy.
    let Some(icon) = chosen.or_else(|| app.applicationIconImage()) else {
        return;
    };
    let size = icon.size();
    let draw = block2::RcBlock::new(move |rect: NSRect| -> Bool {
        icon.drawInRect(rect);
        let w = rect.size.width;
        let d = w * PAUSED_BADGE_SHARE;
        let x = rect.origin.x + w - d;
        let y = rect.origin.y + rect.size.height - d;
        NSColor::systemGrayColor().setFill();
        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(x, y), NSSize::new(d, d)))
            .fill();
        // The moon: a white disc with a grey disc over its upper right.
        let m = d * 0.5;
        let mx = x + (d - m) / 2.0;
        let my = y + (d - m) / 2.0;
        NSColor::whiteColor().setFill();
        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
            NSPoint::new(mx, my),
            NSSize::new(m, m),
        ))
        .fill();
        let cut = m * 0.8;
        NSColor::systemGrayColor().setFill();
        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
            NSPoint::new(mx + m - cut * 0.8, my + m - cut * 0.85),
            NSSize::new(cut, cut),
        ))
        .fill();
        Bool::YES
    });
    let badged = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    // SAFETY: a valid image, set on the main thread.
    unsafe { app.setApplicationIconImage(Some(&badged)) };
}

/// The "Reduce motion" accessibility switch.
pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// The "Increase contrast" accessibility switch.
pub fn increase_contrast() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

/// Observes `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification` on
/// the workspace notification centre for the life of the process. The centre
/// keeps the observer and its block, so the returned token is not stored.
pub fn on_accessibility_display_change(changed: impl Fn() + Send + Sync + 'static) {
    use objc2_app_kit::NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification;
    let block = block2::RcBlock::new(
        move |_: std::ptr::NonNull<objc2_foundation::NSNotification>| changed(),
    );
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: no sender filter (`obj` is nil), the block is `Send + Sync` so
    // it may run on whichever queue posts the notification.
    let _token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
            None,
            None,
            &block,
        )
    };
}

/// The bytes of ringtone `id`; an unknown id falls back to the default.
fn ringtone_bytes(id: &str) -> &'static [u8] {
    sounds::find(id)
        .filter(|s| s.kind == sounds::Kind::Ringtone)
        .or_else(|| sounds::find(sounds::DEFAULT_RINGTONE))
        .map_or(&[], |s| s.bytes)
}

/// The bytes of notification sound `id`; an unknown id falls back to the
/// default.
fn notification_bytes(id: &str) -> &'static [u8] {
    sounds::find(id)
        .filter(|s| s.kind == sounds::Kind::Notification)
        .or_else(|| sounds::find(sounds::DEFAULT_NOTIFICATION))
        .map_or(&[], |s| s.bytes)
}

/// A new `NSSound` over the catalogue `bytes`.
fn make_sound(bytes: &[u8]) -> Option<objc2::rc::Retained<objc2_app_kit::NSSound>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;
    let data = NSData::with_bytes(bytes);
    NSSound::initWithData(NSSound::alloc(), &data)
}

/// Plays ringtone `id` through `NSSound`; the returned closure stops it.
/// `None` when the sound cannot be made.
pub fn play_ringtone(id: &str, looped: bool, output: Option<&str>) -> Option<Box<dyn FnOnce()>> {
    let sound = make_sound(ringtone_bytes(id))?;
    sound.setLoops(looped);
    if let Some(uid) = output.and_then(calls::native::output_device_id) {
        sound.setPlaybackDeviceIdentifier(Some(&objc2_foundation::NSString::from_str(&uid)));
    }
    if !sound.play() {
        return None;
    }
    Some(Box::new(move || {
        sound.stop();
    }))
}

impl super::playback::Playing for objc2::rc::Retained<objc2_app_kit::NSSound> {
    fn stop(&self) {
        objc2_app_kit::NSSound::stop(self);
    }
}

thread_local! {
    // The notification sound being played; stopped when the next one starts
    // (a second press restarts it).
    static NOTIFICATION_SOUND: std::cell::RefCell<
        super::playback::Playback<objc2::rc::Retained<objc2_app_kit::NSSound>>,
    > = std::cell::RefCell::default();
}

/// Plays notification sound `id` once; a second call restarts it (the held
/// sound is stopped first). Does nothing when the sound cannot be made.
pub fn play_notification_sound(id: &str) {
    let sound = make_sound(notification_bytes(id));
    NOTIFICATION_SOUND.with(|slot| {
        // Stop first: `play` on a sound that is already playing does nothing.
        slot.borrow_mut().replace(None);
        if let Some(sound) = sound {
            let started = sound.play();
            slot.borrow_mut().replace(started.then_some(sound));
        }
    });
}

/// Whether the app has a Dock icon and menu bar (`Regular`) or runs without
/// either (`Accessory`, headless mode).
pub fn set_dock_visible(visible: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let policy = if visible {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    NSApplication::sharedApplication(mtm).setActivationPolicy(policy);
    // The Dock tile is rebuilt on a policy change; redraw the paused badge.
    refresh_dock_icon();
}

/// Makes a GPUI window ignore mouse events (`setIgnoresMouseEvents: YES`) and
/// stay out of captures (`setSharingType: NSWindowSharingNone`). Windows
/// without an AppKit view (tests) are left alone.
pub fn set_window_click_through(window: &gpui::Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // NSWindowSharingNone
    const SHARING_NONE: usize = 0;
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view is the live content view of a GPUI window on the main
    // thread; `setIgnoresMouseEvents:` takes a BOOL and `setSharingType:` an
    // NSUInteger, both plain value arguments.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let _: () = msg_send![ns_window, setIgnoresMouseEvents: true];
        let _: () = msg_send![ns_window, setSharingType: SHARING_NONE];
    }
}

/// Strips the AppKit frame from a GPUI window: style mask Borderless (keeping
/// only the non-activating panel bit), no shadow, not opaque. Windows
/// without an AppKit view (tests) are left alone.
pub fn set_window_frameless(window: &gpui::Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // NSWindowStyleMaskNonactivatingPanel
    const NONACTIVATING_PANEL: usize = 1 << 7;
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view is the live content view of a GPUI window on the main
    // thread; `styleMask` is an NSUInteger, `setStyleMask:` takes one, and
    // `setHasShadow:` and `setOpaque:` take a BOOL.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let mask: usize = msg_send![ns_window, styleMask];
        let _: () = msg_send![ns_window, setStyleMask: mask & NONACTIVATING_PANEL];
        let _: () = msg_send![ns_window, setHasShadow: false];
        let _: () = msg_send![ns_window, setOpaque: false];
    }
}

/// Sets the NSWindow level of a GPUI window: `NSFloatingWindowLevel` (above
/// other apps' normal windows, also on every Space and over full-screen apps)
/// or `NSNormalWindowLevel`. Windows without an AppKit view (tests) are left
/// alone.
pub fn set_window_on_top(window: &gpui::Window, on_top: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // NSNormalWindowLevel, NSFloatingWindowLevel
    const NORMAL: isize = 0;
    const FLOATING: isize = 3;
    // NSWindowCollectionBehaviorCanJoinAllSpaces | FullScreenAuxiliary
    const ON_TOP_SPACES: usize = (1 << 0) | (1 << 8);
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view is the live content view of a GPUI window on the main
    // thread; `window`, `setLevel:` and `setCollectionBehavior:` are plain
    // NSView / NSWindow messages with value arguments.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let level = if on_top { FLOATING } else { NORMAL };
        let _: () = msg_send![ns_window, setLevel: level];
        let behavior: usize = msg_send![ns_window, collectionBehavior];
        let behavior = if on_top {
            behavior | ON_TOP_SPACES
        } else {
            behavior & !ON_TOP_SPACES
        };
        let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
    }
}

/// Caps the Metal drawable pool of `layer` and of every Metal layer under it
/// at `count`. Other layers are left alone.
pub fn limit_layer_drawables(layer: &objc2::runtime::AnyObject, count: usize) {
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    // SAFETY: `respondsToSelector:` is NSObject's; `setMaximumDrawableCount:`
    // takes an NSUInteger and is only sent to a layer that answers it
    // (CAMetalLayer); `sublayers` is a CALayer's NSArray, possibly nil.
    unsafe {
        let metal: bool = msg_send![layer, respondsToSelector: sel!(setMaximumDrawableCount:)];
        if metal {
            let _: () = msg_send![layer, setMaximumDrawableCount: count];
        }
        let responds: bool = msg_send![layer, respondsToSelector: sel!(sublayers)];
        if !responds {
            return;
        }
        let subs: *mut AnyObject = msg_send![layer, sublayers];
        if subs.is_null() {
            return;
        }
        let n: usize = msg_send![subs, count];
        for i in 0..n {
            let sub: *mut AnyObject = msg_send![subs, objectAtIndex: i];
            if let Some(sub) = sub.as_ref() {
                limit_layer_drawables(sub, count);
            }
        }
    }
}

/// Caps the Metal drawable pool of a GPUI window's layers at `count`.
/// Windows without an AppKit view (tests) are left alone.
pub fn limit_window_drawables(window: &gpui::Window, count: usize) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view is the live content view of a GPUI window on the main
    // thread; `layer` returns its backing CALayer or nil.
    let layer: *mut AnyObject = unsafe { msg_send![view, layer] };
    // SAFETY: a non-null `layer` is a live CALayer the view retains.
    if let Some(layer) = unsafe { layer.as_ref() } {
        limit_layer_drawables(layer, count);
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

/// Seconds since the last input event in the login session (any app).
pub fn system_idle() -> Option<std::time::Duration> {
    // kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType
    const COMBINED_SESSION: i32 = 0;
    const ANY_INPUT: u32 = !0;
    // SAFETY: a pure query with plain value arguments.
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION, ANY_INPUT) };
    (secs.is_finite() && secs >= 0.0).then(|| std::time::Duration::from_secs_f64(secs))
}

/// Observes `NSWorkspaceWillSleepNotification` and
/// `NSWorkspaceDidWakeNotification` on the main queue for the life of the app.
pub fn watch_sleep_wake(tx: futures::channel::mpsc::UnboundedSender<bool>) {
    use block2::RcBlock;
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{NSNotification, NSOperationQueue};
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let queue = NSOperationQueue::mainQueue();
    // SAFETY: the notification names are AppKit's static strings.
    let names = unsafe {
        [
            (NSWorkspaceWillSleepNotification, false),
            (NSWorkspaceDidWakeNotification, true),
        ]
    };
    for (name, woke) in names {
        let tx = tx.clone();
        let block = RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
            let _ = tx.unbounded_send(woke);
        });
        // SAFETY: the block lives as long as the observer, which the app
        // keeps for its whole life (leaked on purpose: one per process).
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                Some(&queue),
                &block,
            )
        };
        std::mem::forget(observer);
    }
}
