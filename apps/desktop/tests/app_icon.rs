//! The App icon setting: which variant and logo colours each style resolves to.

use parla::app_icon::{IconVariant, icon_svg, resolve};
use settings::AppIconStyle;
use themes::{Appearance, LogoTokens, color};

fn custom() -> LogoTokens {
    let mut t = LogoTokens::defaults(Appearance::Dark);
    t.background = color::rgb_to_hsla(gpui::rgb(0x102030));
    t.accent_1 = color::rgb_to_hsla(gpui::rgb(0x0a0b0c));
    t
}

#[test]
fn light_and_dark_ignore_the_system_and_the_theme() {
    assert_eq!(
        resolve(AppIconStyle::Light, true, &custom()),
        IconVariant::Light
    );
    assert_eq!(
        resolve(AppIconStyle::Dark, false, &custom()),
        IconVariant::Dark
    );
}

#[test]
fn auto_follows_the_system_appearance() {
    assert_eq!(
        resolve(AppIconStyle::Auto, false, &custom()),
        IconVariant::Light
    );
    assert_eq!(
        resolve(AppIconStyle::Auto, true, &custom()),
        IconVariant::Dark
    );
}

#[test]
fn themed_carries_the_active_theme_logo_colours() {
    let t = custom();
    assert_eq!(
        resolve(AppIconStyle::Themed, false, &t),
        IconVariant::Themed(t)
    );
}

#[test]
fn variants_render_with_their_own_colours() {
    let light = icon_svg(&IconVariant::Light);
    let dark = icon_svg(&IconVariant::Dark);
    assert!(light.contains("#f8f7f5"), "light plate");
    assert!(dark.contains("#121215"), "dark plate");
    assert_ne!(light, dark);
    let themed = icon_svg(&IconVariant::Themed(custom()));
    assert!(themed.contains("#102030") && themed.contains("#0a0b0c"));
}

#[test]
fn themed_falls_back_to_the_appearance_colours_for_an_unset_theme() {
    // `themes::parla_tokens` fills unset `logo.*` tokens from these defaults.
    let d = LogoTokens::defaults(Appearance::Light);
    assert_eq!(
        icon_svg(&resolve(AppIconStyle::Themed, false, &d)),
        icon_svg(&IconVariant::Light)
    );
}

#[test]
fn icon_rgba_has_the_requested_size() {
    for px in [16, 32, 48, 64] {
        let img = parla::app_icon::icon_rgba(&IconVariant::Dark, px);
        assert_eq!((img.width(), img.height()), (px, px));
    }
}

#[test]
fn icon_rgba_light_and_dark_plates_differ() {
    let light = parla::app_icon::icon_rgba(&IconVariant::Light, 64);
    let dark = parla::app_icon::icon_rgba(&IconVariant::Dark, 64);
    // A corner of the plate body (the rounded corner itself is transparent).
    let (l, d) = (light.get_pixel(2, 32).0, dark.get_pixel(8, 32).0);
    assert_eq!(l[3], 255, "the plate is opaque");
    assert_eq!(d[3], 255);
    assert!(l[0] > 200 && d[0] < 60, "light {l:?} dark {d:?}");
}

#[test]
fn icon_rgba_fills_the_canvas_with_the_plate() {
    // Full bleed: the plate reaches the edges, only the rounded corners are clear.
    let img = parla::app_icon::icon_rgba(&IconVariant::Dark, 64);
    assert_eq!(img.get_pixel(0, 0).0[3], 0, "rounded corner is transparent");
    assert_eq!(img.get_pixel(32, 0).0[3], 255, "edge midpoint is plate");
    assert_eq!(img.get_pixel(0, 32).0[3], 255);
}

#[test]
fn icon_rgba_themed_uses_the_theme_background() {
    let img = parla::app_icon::icon_rgba(&IconVariant::Themed(custom()), 64);
    let p = img.get_pixel(2, 32).0;
    assert_eq!([p[0], p[1], p[2]], [0x10, 0x20, 0x30]);
}

#[gpui::test]
fn auto_reads_the_recorded_system_appearance(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        themes::set_system_appearance(cx, gpui::WindowAppearance::Dark);
        assert!(parla::app_icon::system_dark(cx));
        themes::set_system_appearance(cx, gpui::WindowAppearance::Light);
        assert!(!parla::app_icon::system_dark(cx));
    });
}
