//! The workspace badge on the left rail: initials on a colour derived from the name.

use domain::ImageRef;
use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Styled as _, Window, div, img, prelude::FluentBuilder as _, size,
};

use themes::{ActiveTheme as _, parla_tokens};

use crate::media::{ImageState, with_image_cache};

/// Side of the square badge.
pub const SIZE: gpui::Pixels = themes::metrics::LAYOUT_WORKSPACE_BADGE;

/// Up to two initials: the first letters of the first two words, or the first
/// two letters of a single word. `?` for an empty name.
pub fn initials(name: &str) -> String {
    let mut words = name
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric));
    let first = words.next();
    let second = words.next();
    let pick = |w: &str, n: usize| -> String {
        w.chars().filter(|c| c.is_alphanumeric()).take(n).collect()
    };
    let s = match (first, second) {
        (Some(a), Some(b)) => format!("{}{}", pick(a, 1), pick(b, 1)),
        (Some(a), None) => pick(a, 2),
        _ => String::new(),
    };
    if s.is_empty() {
        "?".into()
    } else {
        s.to_uppercase()
    }
}

/// [`initials`] as the string an element shows, built in place: one
/// allocation instead of one per intermediate string, none for `?`. Avatars
/// call it for every row they draw.
pub fn initials_shared(name: &str) -> gpui::SharedString {
    let mut words = name
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric));
    let (first, second) = (words.next(), words.next());
    fn letters(w: &str, n: usize) -> impl Iterator<Item = char> + '_ {
        w.chars().filter(|c| c.is_alphanumeric()).take(n)
    }
    // Two letters; an upper-cased letter is at most three chars of four bytes.
    let mut buf = [0u8; 24];
    let mut len = 0;
    let picked = match (first, second) {
        (Some(a), Some(b)) => letters(a, 1).chain(letters(b, 1)),
        (Some(a), None) => letters(a, 2).chain(letters("", 0)),
        _ => return gpui::SharedString::new_static("?"),
    };
    for c in picked.flat_map(char::to_uppercase) {
        len += c.encode_utf8(&mut buf[len..]).len();
    }
    match std::str::from_utf8(&buf[..len]) {
        Ok(s) => gpui::SharedString::from(std::sync::Arc::<str>::from(s)),
        Err(_) => initials(name).into(),
    }
}

/// A stable hue in `0.0..1.0` for the name (FNV-1a).
pub fn hue(name: &str) -> f32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    (h % 360) as f32 / 360.0
}

/// The badge element: the team icon once it is loaded (through the media
/// cache), initials on a colour until then and when it cannot be fetched.
pub fn workspace_badge(name: &str, icon: Option<ImageRef>) -> AnyElement {
    workspace_badge_styled(name, icon, SIZE, themes::metrics::RADIUS_MD, 1.0, None)
}

/// [`workspace_badge`] with its fill or picture at `strength` over `ground`:
/// main faded the whole badge as one image, so its initials stayed white on
/// the pale fill in light and grey in dark. Element opacity would fade the
/// initials over the already-faded fill; [`themes::color::faded`] keeps main's
/// look.
pub fn workspace_badge_dimmed(
    name: &str,
    icon: Option<ImageRef>,
    strength: f32,
    ground: gpui::Hsla,
) -> AnyElement {
    workspace_badge_dimmed_sized(
        name,
        icon,
        SIZE,
        themes::metrics::RADIUS_MD,
        strength,
        ground,
    )
}

/// [`workspace_badge_dimmed`] at another side and corner radius (the workspace
/// picker's logo).
pub fn workspace_badge_dimmed_sized(
    name: &str,
    icon: Option<ImageRef>,
    side: gpui::Pixels,
    radius: gpui::Pixels,
    strength: f32,
    ground: gpui::Hsla,
) -> AnyElement {
    workspace_badge_styled(name, icon, side, radius, strength, Some(ground))
}

/// [`workspace_badge`] at another side and corner radius (the rail's tile).
pub fn workspace_badge_sized(
    name: &str,
    icon: Option<ImageRef>,
    side: gpui::Pixels,
    radius: gpui::Pixels,
) -> AnyElement {
    workspace_badge_styled(name, icon, side, radius, 1.0, None)
}

fn workspace_badge_styled(
    name: &str,
    icon: Option<ImageRef>,
    side: gpui::Pixels,
    radius: gpui::Pixels,
    strength: f32,
    ground: Option<gpui::Hsla>,
) -> AnyElement {
    WorkspaceBadge {
        name: name.to_string(),
        icon,
        side,
        radius,
        strength,
        ground,
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct WorkspaceBadge {
    name: String,
    icon: Option<ImageRef>,
    side: gpui::Pixels,
    radius: gpui::Pixels,
    /// Strength of the fill or picture; the initials are composited over
    /// `ground` at the same strength, as main's group opacity drew them.
    strength: f32,
    /// The ground a dimmed badge sits on; `None` at full strength.
    ground: Option<gpui::Hsla>,
}

impl WorkspaceBadge {
    fn initials(&self, cx: &App) -> AnyElement {
        let fill = themes::avatar_fill(hue(&self.name), cx.theme());
        let text = parla_tokens(cx.theme()).avatar_text;
        let fade = |colour: gpui::Hsla| match self.ground {
            Some(ground) => themes::color::faded(colour, ground, self.strength),
            None => colour,
        };
        div()
            .debug_selector(|| "workspace-badge-initials".into())
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .rounded(self.radius)
            .bg(fade(fill))
            .text_color(fade(text))
            .font_weight(FontWeight::BOLD)
            .child(initials(&self.name))
            .into_any_element()
    }
}

impl RenderOnce for WorkspaceBadge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let image = match &self.icon {
            Some(src) => {
                let scale = window.scale_factor();
                let boxed = size(self.side, self.side);
                let win = Some(window.window_handle().window_id());
                match with_image_cache(win, cx, |c, cx| c.get(src, boxed, scale, cx)) {
                    Some(ImageState::Ready(image)) => Some(image),
                    _ => None,
                }
            }
            None => None,
        };
        let inner = match image {
            Some(image) => img(image)
                .debug_selector(|| "workspace-badge-icon".into())
                .size_full()
                .rounded(self.radius)
                .when(self.strength < 1.0, |img| img.opacity(self.strength))
                .into_any_element(),
            None => self.initials(cx),
        };
        div()
            .debug_selector(|| "workspace-badge".into())
            .size(self.side)
            .rounded(self.radius)
            .overflow_hidden()
            .child(inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_cases() {
        assert_eq!(initials("Acme Corp"), "AC");
        assert_eq!(initials("acme"), "AC");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("Acme - Corp Inc"), "AC");
        assert_eq!(initials("x"), "X");
    }

    #[test]
    fn shared_initials_match_initials() {
        for name in [
            "Acme Corp",
            "acme",
            "  ",
            "",
            "Acme - Corp Inc",
            "x",
            "ßeta straße",
            "ǆ ŉ",
            "éa",
            "- -",
            "日本 語",
            "a1 2b",
        ] {
            assert_eq!(initials_shared(name).as_ref(), initials(name), "{name:?}");
        }
    }

    #[test]
    fn hue_is_stable_and_in_range() {
        assert_eq!(hue("Acme"), hue("Acme"));
        assert!((0.0..1.0).contains(&hue("Acme")));
        assert_ne!(hue("Acme"), hue("Globex"));
    }
}
