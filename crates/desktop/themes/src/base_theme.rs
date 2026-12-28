//! Maps Parla's design tokens into the `gpui_base::Theme` global that the
//! adopted Base primitives read.
//!
//! Every colour comes from the active theme and every size from
//! [`crate::metrics`]; nothing here is a literal. [`install`] runs after every
//! [`crate::apply`], so a theme or accent change refreshes the Base global in
//! the same step.

use gpui::{App, Pixels, px};
use gpui_base::theme_tokens::{
    ColorTokens, RadiusTokens, SpacingTokens, TextStyleToken, TypographyTokens,
};
use gpui_base::{ScrollbarStyles, ScrollbarTheme, Theme, ThemeAppearance};
use settings::{Settings, SettingsStore};

use crate::model::Appearance;
use crate::typography::{ExplicitFonts, explicit_fonts, resolve_fonts, substitute};
use crate::{ActiveTheme as _, metrics, parla_tokens};

/// The Base theme for `theme`, with the fonts of [`resolve_fonts`].
pub fn from_theme(
    theme: &crate::Theme,
    settings: Option<&Settings>,
    explicit: ExplicitFonts,
) -> Theme {
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let mut base = Theme::default();
    base.appearance = match theme.appearance {
        Appearance::Light => ThemeAppearance::Light,
        Appearance::Dark => ThemeAppearance::Dark,
    };

    let mut palette = match theme.appearance {
        Appearance::Light => ColorTokens::light(),
        Appearance::Dark => ColorTokens::dark(),
    };
    palette.background = colors.background;
    palette.foreground = colors.text;
    palette.surface = colors.surface_background;
    palette.surface_foreground = colors.text;
    palette.primary = colors.element_background;
    palette.primary_foreground = colors.text_on_accent;
    palette.secondary = colors.panel_background;
    palette.secondary_foreground = colors.text;
    palette.muted = colors.element_hover;
    palette.muted_foreground = colors.text_muted;
    palette.accent = colors.accent_soft;
    palette.accent_foreground = tokens.accent_soft_text;
    palette.destructive = theme.status().error;
    palette.destructive_foreground = tokens.danger_text;
    palette.border = colors.border;
    palette.input = tokens.border_control;
    palette.ring = colors.border_focused;
    palette.selection = colors.element_selected;
    base.tokens.colors = palette;

    let mut radius = RadiusTokens::default();
    radius.none = metrics::SPACE_0;
    radius.sm = metrics::radius_sm();
    radius.md = metrics::radius_md();
    radius.lg = metrics::radius_lg();
    radius.xl = metrics::radius_xl();
    radius.full = metrics::radius_full();
    base.tokens.radius = radius;

    let mut spacing = SpacingTokens::default();
    spacing.xxs = metrics::SPACE_1;
    spacing.xs = metrics::SPACE_2;
    spacing.sm = metrics::SPACE_4;
    spacing.md = metrics::SPACE_5;
    spacing.lg = metrics::SPACE_6;
    spacing.xl = metrics::SPACE_8;
    spacing.xxl = metrics::SPACE_9;
    base.tokens.spacing = spacing;

    let mut typography = TypographyTokens::default();
    let fonts = resolve_fonts(Some(theme), settings, explicit);
    typography.sans = fonts.ui.to_string().into();
    typography.mono = fonts.mono.to_string().into();
    typography.xs = text_style(metrics::font_size_xs());
    typography.sm = text_style(metrics::font_size_sm());
    typography.md = text_style(px(fonts.size));
    typography.lg = text_style(metrics::font_size_lg());
    typography.xl = text_style(metrics::font_size_xl());
    typography.mono_md = text_style(metrics::font_size_sm());
    base.tokens.typography = typography;

    // Every `gpui_base::Scrollbar`: a pill thumb in the theme's thumb colours
    // (the Base default is a square thumb tinted from the text colour).
    let (thumb, thumb_hover) = (tokens.scrollbar_thumb, tokens.scrollbar_thumb_hover);
    let track = tokens.scrollbar_track;
    base.scrollbar = ScrollbarTheme::new().with_styles(
        ScrollbarStyles::default()
            .track(|t| t.bg(track))
            .thumb(|t| t.bg(thumb).radius(metrics::radius_full()))
            .thumb_hover(|t| t.bg(thumb_hover).radius(metrics::radius_full()))
            .thumb_active(|t| t.bg(thumb_hover).radius(metrics::radius_full())),
    );

    base
}

/// Installs the Base theme for the active Parla theme.
pub fn install(cx: &mut App) {
    if !crate::model::has_active(cx) {
        return;
    }
    let theme = cx.theme().clone();
    let settings = cx.try_global::<SettingsStore>().map(SettingsStore::current);
    let mut mapped = from_theme(&theme, settings, explicit_fonts(cx));
    let mut fonts = resolve_fonts(Some(&theme), settings, explicit_fonts(cx));
    substitute(cx, &mut fonts);
    mapped.tokens.typography.sans = fonts.ui.to_string().into();
    mapped.tokens.typography.mono = fonts.mono.to_string().into();
    cx.set_global(mapped);
}

fn text_style(size: Pixels) -> TextStyleToken {
    let mut style = TextStyleToken::default();
    style.size = size;
    style.line_height = px(size.as_f32() * metrics::line_height_body());
    style.weight = metrics::font_weight_regular();
    style
}
