//! The App icon setting (Appearance page): which icon the Dock and the app
//! switcher show while Parla runs. This module is platform-neutral; it maps the
//! style, the system appearance and the active theme's logo colours to one
//! variant and to that variant's SVG. Each platform turns the SVG into its own
//! icon image: macOS the Dock icon (`platform::set_app_icon`), Windows the
//! title bar and taskbar icon of every open window (WM_SETICON), Linux the X11
//! `_NET_WM_ICON` of windows opened afterwards (GPUI has no setter for a live
//! window; Wayland has no per-window icon, the desktop's icon theme and the
//! `app_id` decide).

use gpui::App;
use settings::{AppIconStyle, SettingsStore};
use themes::{ActiveTheme as _, Appearance, LogoTokens};

/// One resolved icon: the light or dark logo, or the logo in the active
/// theme's six logo colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IconVariant {
    Light,
    Dark,
    Themed(LogoTokens),
}

/// The variant `style` shows. `Auto` follows the system appearance;
/// `theme_logo` is the active theme's resolved logo colours (unset tokens
/// already fall back to the light or dark logo by the theme's appearance).
pub fn resolve(style: AppIconStyle, system_dark: bool, theme_logo: &LogoTokens) -> IconVariant {
    match style {
        AppIconStyle::Light => IconVariant::Light,
        AppIconStyle::Dark => IconVariant::Dark,
        AppIconStyle::Auto if system_dark => IconVariant::Dark,
        AppIconStyle::Auto => IconVariant::Light,
        AppIconStyle::Themed => IconVariant::Themed(*theme_logo),
    }
}

/// The logo colours of `variant`.
pub fn tokens(variant: &IconVariant) -> LogoTokens {
    match variant {
        IconVariant::Light => LogoTokens::defaults(Appearance::Light),
        IconVariant::Dark => LogoTokens::defaults(Appearance::Dark),
        IconVariant::Themed(t) => *t,
    }
}

/// The icon artwork of `variant`: the recoloured logo on the rounded plate
/// (1024 canvas, 824 body), as SVG text.
pub fn icon_svg(variant: &IconVariant) -> String {
    components::logo::app_icon_svg(&tokens(variant))
}

/// The icon of `variant` as RGBA pixels, `size` px square, for the window
/// icons of Windows and Linux. The macOS artwork has a 100 px margin around
/// its plate (the Dock expects it); a title bar or taskbar has no such
/// margin, so the render is cropped to the plate (full bleed, rounded
/// corners kept) and the icon is not 20% smaller than its neighbours.
pub fn icon_rgba(variant: &IconVariant, size: u32) -> image::RgbaImage {
    // The plate's inset and body in the 1024 canvas (see `components::logo`).
    const INSET: f32 = 100.0;
    const BODY: f32 = 824.0;
    let svg = icon_svg(variant);
    let tree = resvg::usvg::Tree::from_data(
        svg.as_bytes(),
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .expect("the app icon svg is valid");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).expect("a non-zero icon size");
    let scale = size as f32 / BODY;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_translate(-INSET * scale, -INSET * scale)
            .pre_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    image::RgbaImage::from_raw(size, size, rgba).expect("pixel count matches the size")
}

/// Applies the setting to the platform icon: at start, when the settings
/// change, and when the active theme changes (event-driven, no timers).
pub fn sync(cx: &mut App) {
    let Some(style) = cx
        .try_global::<SettingsStore>()
        .map(|s| s.current().app_icon)
    else {
        return;
    };
    let theme_logo = themes::parla_tokens(cx.theme()).logo;
    #[cfg(target_os = "macos")]
    {
        // Auto keeps the bundle icon: it follows the system appearance itself.
        let svg =
            (style != AppIconStyle::Auto).then(|| icon_svg(&resolve(style, false, &theme_logo)));
        crate::platform::set_app_icon(style, svg);
        // Auto shows the bundle icon, which flips with the system appearance;
        // a paused badge baked from the old look is drawn again.
        crate::platform::refresh_dock_icon();
    }
    #[cfg(not(target_os = "macos"))]
    sync_window_icons(cx, resolve(style, system_dark(cx), &theme_logo));
}

/// Whether the system appearance is dark (what Auto follows): the value the
/// theme follows, so both agree. `app_state::system_appearance_changed` re-runs
/// `sync` on every change, whatever the theme mode.
pub fn system_dark(cx: &App) -> bool {
    use gpui::WindowAppearance::{Dark, VibrantDark};
    matches!(themes::system_appearance(cx), Dark | VibrantDark)
}

/// The variant whose images the platform holds now; renders are skipped while
/// it is unchanged.
#[cfg(not(target_os = "macos"))]
static CURRENT: std::sync::Mutex<Option<IconVariant>> = std::sync::Mutex::new(None);

#[cfg(not(target_os = "macos"))]
fn sync_window_icons(cx: &mut App, variant: IconVariant) {
    let changed = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).as_ref() != Some(&variant);
    if !changed {
        // The windows already hold this variant (the opened hook covers new ones).
        return;
    }
    // Recorded only after the platform took the icons, so a failed attempt
    // is retried on the next change.
    if crate::platform::set_window_icons(&variant, icon_rgba) {
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(variant);
    }
    apply_to_open_windows(cx);
    crate::platform::release_old_window_icons();
}

/// Gives every open window the current icon (Windows; elsewhere a no-op).
/// Also runs when a window has just opened, so a new window is not left with
/// the default icon.
pub fn apply_to_open_windows(cx: &mut App) {
    #[cfg(target_os = "windows")]
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| {
            crate::platform::apply_window_icon(window)
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = cx;
}

/// Runs when a window has opened: gives it the icon and caps its Metal
/// drawables (`platform::limit_window_drawables`).
fn window_opened(cx: &mut App) {
    apply_to_open_windows(cx);
    crate::platform::limit_window_drawables(cx);
}

/// Starts keeping the icon in step with the setting and the theme.
pub fn init(cx: &mut App) {
    cx.observe_global::<SettingsStore>(sync).detach();
    themes::observe_theme(cx, sync);
    components::open_window::set_opened_hook(cx, window_opened);
    sync(cx);
}
