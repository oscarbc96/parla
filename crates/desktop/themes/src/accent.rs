//! Global accent presets: recolours the accent tokens of a theme.
//!
//! The preset colours are the `accent-presets` of `docs/design/parla.tokens.json`;
//! a theme file replaces them and their strengths with its `accents.*` keys.
//! `Brand` leaves the theme as it is; any other preset replaces the accent fill, its
//! text, soft wash and soft text, nudging each toward the theme's text colour until it
//! reads at 4.5:1 on every ground it sits on (WCAG AA).

use gpui::{Hsla, rgba};
use settings::AccentPreset;

use crate::color::{hsla_to_rgba, rgb_to_hsla};
use crate::model::{Appearance, Theme, ThemeColors};
use crate::parla_tokens::{AccentDefaults, backdrop, black_or_white};
use crate::theme_json::{contrast, readable_on};

fn opaque(rgb: u32) -> Hsla {
    rgb_to_hsla(rgba((rgb << 8) | 0xff))
}

/// `c` without its alpha: an accent fill and the text on it are solid.
fn solid(mut c: Hsla) -> Hsla {
    c.a = 1.0;
    c
}

/// The lowest wash or tint: a weaker selection cannot be seen.
const VISIBLE: f32 = 0.05;

/// The contrast of `text` on an opaque `ground`, as drawn (with its alpha).
fn reads(text: Hsla, ground: Hsla) -> f32 {
    contrast(over(text, ground), ground)
}

/// `want`, at least [`VISIBLE`], lowered until `text` stays readable on `fill`
/// at that strength over every ground: 4.5:1 where the theme's text reads so
/// without it, else never above `default` nor worse than at `default`.
/// Legibility wins over the lowest strength.
fn legible(fill: Hsla, want: f32, default: f32, text: Hsla, grounds: &[Hsla]) -> f32 {
    let at = |ground: Hsla, strength: f32| {
        let mut top = fill;
        top.a = strength;
        reads(text, over(top, ground))
    };
    let faint = |g: &Hsla| reads(text, *g) < 4.5;
    let holds = |strength: f32| {
        grounds.iter().all(|g| {
            let need = if faint(g) { at(*g, default) } else { 4.5 };
            at(*g, strength) >= need
        })
    };
    let mut strength = want.max(VISIBLE);
    if grounds.iter().any(faint) {
        strength = strength.min(default);
    }
    while strength > 0.0 {
        if holds(strength) {
            return strength;
        }
        strength -= 0.01;
    }
    if grounds.iter().all(faint) {
        default
    } else {
        0.0
    }
}

/// `top` over an opaque `under`.
pub fn over(top: Hsla, under: Hsla) -> Hsla {
    let (t, u) = (hsla_to_rgba(top), hsla_to_rgba(under));
    let mix = |a: f32, b: f32| a * t.a + b * (1.0 - t.a);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgb_to_hsla(rgba(
        (byte(mix(t.r, u.r)) << 24)
            | (byte(mix(t.g, u.g)) << 16)
            | (byte(mix(t.b, u.b)) << 8)
            | 0xff,
    ))
}

/// `from` moved toward `toward` in small steps until it reads at `min` on every ground.
fn readable(from: Hsla, toward: Hsla, grounds: &[Hsla], min: f32) -> Hsla {
    let (f, t) = (hsla_to_rgba(from), hsla_to_rgba(toward));
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    for step in 0..=20 {
        let k = step as f32 / 20.0;
        let mix = |a: f32, b: f32| a + (b - a) * k;
        let c = rgb_to_hsla(rgba(
            (byte(mix(f.r, t.r)) << 24)
                | (byte(mix(f.g, t.g)) << 16)
                | (byte(mix(f.b, t.b)) << 8)
                | 0xff,
        ));
        if grounds.iter().all(|g| contrast(c, *g) >= min) {
            return c;
        }
    }
    toward
}

impl Theme {
    /// The fill of `preset` in this theme: the file's `accents.*` colour, else
    /// Parla's, and whether it is the file's; `None` for `Brand`.
    fn preset_fill(&self, preset: AccentPreset) -> Option<(Hsla, bool)> {
        let own = self.parla_overrides().accents;
        let d = AccentDefaults::of(self.appearance);
        let (set, default) = match preset {
            AccentPreset::Brand => return None,
            AccentPreset::Ember => (own.ember, d.ember),
            AccentPreset::Amber => (own.amber, d.amber),
            AccentPreset::Coral => (own.coral, d.coral),
            AccentPreset::Ink => (own.ink, d.ink),
        };
        Some((set.map_or_else(|| opaque(default), solid), set.is_some()))
    }

    /// This theme with `preset` applied (a clone for `Brand`).
    pub fn with_accent(&self, preset: AccentPreset) -> Theme {
        let Some((fill, own_fill)) = self.preset_fill(preset) else {
            return self.clone();
        };
        let own = self.parla_overrides().accents;
        let d = AccentDefaults::of(self.appearance);
        let mut c: ThemeColors = *self.colors();
        // A file's own values are also held to the raised ground (popovers,
        // menus, dialogs).
        let all = [
            c.background,
            c.panel_background,
            c.surface_background,
            c.elevated_surface_background,
        ];
        let custom = own_fill || own.wash.is_some() || own.tint.is_some();
        let count = if custom { 4 } else { 3 };
        let mut grounds = all;
        // What the text mixes toward; a file's translucent colours are judged
        // as drawn.
        let mut ink = c.text;
        if custom {
            let base = over(c.background, backdrop(self.appearance));
            grounds = all.map(|g| over(g, base));
            ink = over(c.text, grounds[0]);
        }
        let panel = grounds[1];
        let grounds = &grounds[..count];
        let mut wash = own.wash.unwrap_or(d.wash);
        let mut tint = own.tint.unwrap_or(d.tint);
        // Only a file's own values can break the pairs below; a theme without
        // them looks as it always has.
        if custom {
            wash = legible(fill, wash, d.wash, c.text, grounds);
            tint = legible(fill, tint, d.tint, c.text, &[panel]);
        }
        c.element_background = fill;
        let on = readable_on(
            fill,
            own.on_light.map_or_else(|| opaque(d.on_light), solid),
            own.on_dark.map_or_else(|| opaque(d.on_dark), solid),
        );
        c.text_on_accent = if contrast(on, fill) >= 4.5 {
            on
        } else {
            black_or_white(&[fill])
        };
        c.text_accent = readable(fill, ink, grounds, 4.5);
        c.accent_soft = fill;
        c.accent_soft.a = wash;
        // Focus ring: 3:1 against every ground (WCAG non-text contrast).
        c.border_focused = readable(fill, ink, grounds, 3.0);
        // Selected row: an opaque tint of the fill, so body text stays readable.
        let mut selected = fill;
        selected.a = tint;
        c.element_selected = over(selected, panel);
        let soft: Vec<Hsla> = grounds.iter().map(|g| over(c.accent_soft, *g)).collect();
        let mut parla = self.parla_overrides();
        let mut soft_text = readable(fill, ink, &soft, 4.5);
        if custom {
            if soft.iter().any(|g| contrast(soft_text, *g) < 4.5) {
                soft_text = black_or_white(&soft);
            }
            // Join buttons and success marks: the accent's text may not read
            // on the green.
            let success = over(self.status().success, panel);
            if parla.on_success.is_none() && contrast(c.text_on_accent, success) < 4.5 {
                parla.on_success = Some(black_or_white(&[success]));
            }
        }
        parla.accent_soft_text = Some(soft_text);
        Theme::new(self.name.clone(), self.appearance, c, *self.status(), parla)
            .with_kind(self.kind())
            .with_typography(self.typography().clone())
            .with_motion(*self.motion())
            .with_sizes(self.sizes().clone())
            .with_depth(*self.depth())
            .with_radii(*self.radii())
    }
}

/// The colour of `preset`'s swatch on the Appearance page, for the active
/// theme's appearance. `Brand` is the accent of the theme `settings` selects
/// (before any preset), so a custom theme shows its own accent; the
/// appearance comes from the active theme, not the OS, so a pinned dark theme
/// shows its orange accent on a light desktop.
pub fn accent_swatch(cx: &gpui::App, settings: &settings::Settings, preset: AccentPreset) -> Hsla {
    use crate::model::ActiveTheme as _;
    let appearance = cx.theme().appearance;
    match cx.theme().preset_fill(preset) {
        Some((fill, _)) => fill,
        None => {
            let registry = crate::ThemeRegistry::global(cx);
            // Resolve for the appearance on screen, not the OS's: a pinned
            // mode (or a visual test's forced theme) can differ from it, and
            // the swatch must be the fill the app is using.
            let system = match appearance {
                Appearance::Light => gpui::WindowAppearance::Light,
                Appearance::Dark => gpui::WindowAppearance::Dark,
            };
            let (base, _) = crate::resolve_with_contrast(
                &registry,
                &settings.theme,
                system,
                crate::increase_contrast(cx),
                crate::explicit_themes(cx),
            );
            base.colors().element_background
        }
    }
}
