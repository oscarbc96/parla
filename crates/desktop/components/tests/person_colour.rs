//! The desktop and the phones give a name the same avatar colour.

use gpui::TestAppContext;
use settings::DEFAULT_LIGHT_THEME;
use themes::{HIGH_CONTRAST_LIGHT, ThemeRegistry};

#[gpui::test]
fn the_desktop_fill_is_the_colour_the_phones_get(cx: &mut TestAppContext) {
    cx.update(themes::init_default);
    let (normal, high) = cx.update(|cx| {
        let registry = ThemeRegistry::global(cx);
        (
            registry.get(DEFAULT_LIGHT_THEME).unwrap(),
            registry.get(HIGH_CONTRAST_LIGHT).unwrap(),
        )
    });
    let mut names: Vec<String> = (0..2000).map(|i| format!("person {i}")).collect();
    names.extend(["Ann Lee", "Bo Park", "Zoë Ñandú", ""].map(str::to_owned));
    for name in &names {
        for (theme, high_contrast) in [(&normal, false), (&high, true)] {
            let fill = gpui::Rgba::from(themes::avatar_fill(components::badge::hue(name), theme));
            let byte = |c: f32| u32::from((c * 255.0).round() as u8);
            assert_eq!(
                domain::avatar_argb(name, high_contrast),
                0xFF00_0000 | byte(fill.r) << 16 | byte(fill.g) << 8 | byte(fill.b),
                "{name:?}, high contrast {high_contrast}",
            );
        }
    }
}
