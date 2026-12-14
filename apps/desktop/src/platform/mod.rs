//! Platform-specific pieces. Windows and Linux are no-ops until M7.

pub mod playback;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

/// Whether this process runs from an app bundle that has an identifier. On
/// macOS the system notification centre needs one (`cargo run` has none, so
/// notifications cannot be posted); elsewhere always true.
pub fn is_bundled() -> bool {
    #[cfg(target_os = "macos")]
    return macos::is_bundled();
    #[cfg(not(target_os = "macos"))]
    true
}

/// The main bundle's identifier (macOS, from an app bundle only).
#[cfg(target_os = "macos")]
pub fn bundle_identifier() -> Option<String> {
    macos::bundle_identifier()
}

#[cfg(target_os = "macos")]
pub use macos::MacSchemeHandlers;

/// What macOS says about Parla's notification permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPermission {
    /// Authorized, provisional or ephemeral: notifications can be posted.
    Allowed,
    Denied,
    /// The system has never asked (or the bundle cannot ask).
    Undetermined,
}

impl NotificationPermission {
    /// The word used in the log line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Asks for notification permission (the system prompt appears the first
/// time) and then reports the resulting setting through `tx`, on whichever
/// thread the system answers. Does nothing outside an app bundle: there the
/// UserNotifications framework aborts the process.
pub fn request_notification_permission(
    tx: futures::channel::mpsc::UnboundedSender<NotificationPermission>,
) {
    #[cfg(target_os = "macos")]
    macos::request_notification_permission(tx);
    #[cfg(not(target_os = "macos"))]
    let _ = tx;
}

/// Opens System Settings at Parla's notification pane (macOS only; a no-op
/// elsewhere).
pub fn open_notification_settings() {
    #[cfg(target_os = "macos")]
    macos::open_notification_settings();
}

/// Sets the dock badge (`None` clears it).
pub fn set_badge(count: Option<u32>) {
    #[cfg(target_os = "macos")]
    macos::set_badge(count);
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

/// Draws the paused badge (a grey disc with a moon) over the dock icon, or
/// restores the plain icon (macOS only; a no-op elsewhere).
pub fn set_paused_badge(paused: bool) {
    #[cfg(target_os = "macos")]
    macos::set_paused_badge(paused);
    #[cfg(not(target_os = "macos"))]
    let _ = paused;
}

/// Redraws the paused badge over the current bundle icon (macOS only; a no-op
/// elsewhere). Called after the system appearance changed.
pub fn refresh_dock_icon() {
    #[cfg(target_os = "macos")]
    macos::refresh_dock_icon();
}

/// Sets the Dock and app-switcher icon for the App icon setting (macOS):
/// `svg` is the chosen style's artwork, `None` the bundle icon. A no-op elsewhere.
pub fn set_app_icon(style: settings::AppIconStyle, svg: Option<String>) {
    #[cfg(target_os = "macos")]
    macos::set_app_icon(style, svg);
    #[cfg(not(target_os = "macos"))]
    let _ = (style, svg);
}

/// Hands the platform the window icon of the App icon setting (Windows and
/// Linux): `render` draws `variant` at a pixel size. Windows keeps an icon
/// pair for [`apply_window_icon`]; Linux sets the icon of windows opened from
/// now on (X11 reads it at creation; GPUI cannot change a live window's).
/// False when the icons could not be built (Windows); the caller retries later.
#[cfg(not(target_os = "macos"))]
pub fn set_window_icons(
    variant: &crate::app_icon::IconVariant,
    render: fn(&crate::app_icon::IconVariant, u32) -> image::RgbaImage,
) -> bool {
    #[cfg(target_os = "windows")]
    return self::windows::set_window_icons(variant, render);
    #[cfg(not(target_os = "windows"))]
    {
        crate::window_options::set_window_icon(Some(std::sync::Arc::new(render(variant, 64))));
        true
    }
}

/// Gives `window` the icon set by [`set_window_icons`] (Windows: WM_SETICON on
/// its HWND; a no-op elsewhere and in tests).
pub fn apply_window_icon(window: &gpui::Window) {
    #[cfg(target_os = "windows")]
    self::windows::apply_window_icon(window);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

/// Frees what [`set_window_icons`] replaced, after every open window got the
/// new icon (Windows; a no-op elsewhere).
pub fn release_old_window_icons() {
    #[cfg(target_os = "windows")]
    self::windows::release_old_window_icons();
}

/// Shows or hides the Dock icon (macOS only; headless mode hides it until a
/// window is shown).
pub fn set_dock_visible(visible: bool) {
    #[cfg(target_os = "macos")]
    macos::set_dock_visible(visible);
    #[cfg(not(target_os = "macos"))]
    let _ = visible;
}

/// Makes `window` ignore the mouse and stay out of screen captures (macOS
/// and Windows; a no-op elsewhere and in tests): the border around a shared
/// region.
pub fn set_window_click_through(window: &gpui::Window) {
    #[cfg(target_os = "macos")]
    macos::set_window_click_through(window);
    #[cfg(target_os = "windows")]
    self::windows::set_window_click_through(window);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = window;
}

/// Keeps `window` above other apps' windows (the floating level) or returns
/// it to the normal level (macOS only; a no-op elsewhere and in tests).
pub fn set_window_on_top(window: &gpui::Window, on_top: bool) {
    #[cfg(target_os = "macos")]
    macos::set_window_on_top(window, on_top);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, on_top);
}

/// Whether the Dock icon should show. It only goes away while the tray icon
/// is on: with `with_window` while the window is hidden, with `never` always
/// (menu bar only). Without the tray the icon stays, so the app can be reached.
pub fn dock_visible(tray_on: bool, setting: settings::DockIcon, window_visible: bool) -> bool {
    use settings::DockIcon;
    match setting {
        _ if !tray_on => true,
        DockIcon::Always => true,
        DockIcon::WithWindow => window_visible,
        DockIcon::Never => false,
    }
}

/// Whether the OS asks apps to reduce motion (macOS "Reduce motion"); `false`
/// where the platform has no such query yet.
pub fn reduce_motion() -> bool {
    #[cfg(target_os = "macos")]
    return macos::reduce_motion();
    #[cfg(not(target_os = "macos"))]
    false
}

/// The system's text caret blink rate, `None` when the system turns blinking
/// off. macOS has no public query and uses the default; Windows reads
/// `GetCaretBlinkTime`; Linux reads the GTK 3 `settings.ini`.
#[cfg(target_os = "windows")]
pub fn caret_blink() -> Option<components::caret::BlinkRate> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCaretBlinkTime() -> u32;
    }
    // SAFETY: a plain query with no arguments or pointers.
    components::caret::BlinkRate::from_windows_ms(unsafe { GetCaretBlinkTime() })
}

/// The caret blink rate; see the Windows version.
#[cfg(target_os = "linux")]
pub fn caret_blink() -> Option<components::caret::BlinkRate> {
    use components::caret::BlinkRate;
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let ini = dir.and_then(|d| std::fs::read_to_string(d.join("gtk-3.0/settings.ini")).ok());
    match ini {
        Some(ini) => BlinkRate::from_gtk_settings(&ini),
        None => Some(BlinkRate::DEFAULT),
    }
}

/// The caret blink rate; see the Windows version.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn caret_blink() -> Option<components::caret::BlinkRate> {
    Some(components::caret::BlinkRate::DEFAULT)
}

/// Whether the OS asks apps for more contrast (macOS "Increase contrast");
/// `false` where the platform has no such query (there the high contrast
/// themes are picked by name).
pub fn increase_contrast() -> bool {
    #[cfg(target_os = "macos")]
    return macos::increase_contrast();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Calls `changed` (on any thread) each time the OS accessibility display
/// options change (macOS posts one notification for contrast, motion,
/// transparency and colour switches). Event driven, no polling; a no-op where
/// the platform has no such notification.
pub fn on_accessibility_display_change(changed: impl Fn() + Send + Sync + 'static) {
    #[cfg(target_os = "macos")]
    macos::on_accessibility_display_change(changed);
    #[cfg(not(target_os = "macos"))]
    let _ = changed;
}

/// Plays the ringtone (looping when `looped`); the returned closure stops it.
/// `None` where the platform has no player yet (Windows and Linux, M7).
pub fn play_ringtone(looped: bool) -> Option<Box<dyn FnOnce()>> {
    #[cfg(target_os = "macos")]
    return macos::play_ringtone(looped);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = looped;
        None
    }
}

/// Plays the system alert sound for a notification (macOS only; no-op
/// elsewhere until M7).
pub fn play_notification_sound() {
    #[cfg(target_os = "macos")]
    macos::play_notification_sound();
}

/// How long the whole session has gone without keyboard, mouse or trackpad
/// input (any app), for the idle lock. `None` where the platform has no
/// such query yet (Windows and Linux): the lock then counts from Parla's own
/// last key press.
pub fn system_idle() -> Option<std::time::Duration> {
    #[cfg(target_os = "macos")]
    return macos::system_idle();
    #[cfg(not(target_os = "macos"))]
    None
}

/// Sends `false` when the system goes to sleep and `true` when it wakes, for
/// the idle lock. Returns whether the platform reports them (macOS only).
pub fn watch_sleep_wake(tx: futures::channel::mpsc::UnboundedSender<bool>) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::watch_sleep_wake(tx);
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = tx;
        false
    }
}
