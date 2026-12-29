//! Reads theme-family JSON: `{ "name", "author", "themes": [ { "name", "appearance",
//! "style": { ... } } ] }`. Colour keys in `style` are dotted (`element.selected`),
//! values are `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` strings (strengths such as
//! `accents.wash` are numbers from 0 to 1). Comments and trailing
//! commas are allowed. Unknown keys are ignored and unparsable colours are dropped, so
//! files written for other editors load. The optional `parla` object holds chat tokens.
//! `style` may also set fonts, text sizes, weights and line heights (see
//! [`crate::typography`]), the shadow and ring keys ([`crate::depth`]) and
//! animation lengths and curves (see `motion.rs`); invalid ones are dropped the
//! same way.

use gpui::Hsla;
use serde_json::{Map, Value};

use theme_file::RawTheme;

use crate::color::{hsla_to_rgba, rgb_to_hsla};
use crate::depth::Depth;
use crate::model::{
    Accents, Appearance, Opacities, ParlaOverrides, StatusColors, Theme, ThemeColors,
};
use crate::motion::ThemeMotion;
use crate::radius::Radii;
use crate::sizes::Sizes;
use crate::syntax::{Syntax, SyntaxClass};
use crate::typography::Typography;

/// Parses a colour string (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`), `None`
/// when it is not a hex colour.
pub fn parse_color(text: &str) -> Option<Hsla> {
    theme_file::parse_color(text).map(hex)
}

/// Parses a theme-family file into themes. Fails only when the file is not valid JSON
/// or a theme lacks its `name` or `appearance`.
pub(crate) fn parse_family(bytes: &[u8]) -> anyhow::Result<Vec<Theme>> {
    let family = theme_file::parse_family(bytes)?;
    Ok(family.themes.into_iter().map(build_theme).collect())
}

fn color(style: &Map<String, Value>, key: &str) -> Option<Hsla> {
    style.get(key)?.as_str().and_then(parse_color)
}

/// A strength from 0 to 1; anything but a number is dropped.
fn number(style: &Map<String, Value>, key: &str) -> Option<f32> {
    Some((style.get(key)?.as_f64()? as f32).clamp(0.0, 1.0))
}

/// The strengths of the theme's `opacity` object, clamped to 0 to 1.
fn opacities(style: &Map<String, Value>) -> Opacities {
    let object = style.get("opacity").and_then(Value::as_object);
    let get = |name: &str| number(object?, name);
    Opacities {
        disabled: get("disabled"),
        pending: get("pending"),
        done: get("done"),
        receded: get("receded"),
        inactive: get("inactive"),
        elsewhere: get("elsewhere"),
        typing_rest: get("typing-rest"),
    }
}

/// The set strengths under their theme file names.
fn opacity_entries(o: &Opacities) -> impl Iterator<Item = (&'static str, f32)> {
    [
        ("disabled", o.disabled),
        ("pending", o.pending),
        ("done", o.done),
        ("receded", o.receded),
        ("inactive", o.inactive),
        ("elsewhere", o.elsewhere),
        ("typing-rest", o.typing_rest),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k, v?)))
}

fn accents(style: &Map<String, Value>) -> Accents {
    Accents {
        ember: color(style, "accents.ember"),
        amber: color(style, "accents.amber"),
        coral: color(style, "accents.coral"),
        ink: color(style, "accents.ink"),
        on_light: color(style, "accents.on_light"),
        on_dark: color(style, "accents.on_dark"),
        wash: number(style, "accents.wash"),
        tint: number(style, "accents.tint"),
    }
}

/// The `accents.*` and avatar lines a fork writes: only those the theme sets,
/// as `(style, parla)`.
fn set_accents(o: &ParlaOverrides) -> (Vec<String>, Vec<String>) {
    let a = o.accents;
    let colours = [
        ("ember", a.ember),
        ("amber", a.amber),
        ("coral", a.coral),
        ("ink", a.ink),
        ("on_light", a.on_light),
        ("on_dark", a.on_dark),
    ];
    let strengths = [("wash", a.wash), ("tint", a.tint)];
    let style = colours
        .into_iter()
        .filter_map(|(k, v)| Some(format!("        \"accents.{k}\": \"{}\"", to_hex(v?))))
        .chain(
            strengths
                .into_iter()
                .filter_map(|(k, v)| Some(format!("        \"accents.{k}\": {}", v?))),
        )
        .collect();
    let parla = [
        ("avatar_saturation", o.avatar_saturation),
        ("avatar_lightness", o.avatar_lightness),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some(format!("          \"{k}\": {}", v?)))
    .collect();
    (style, parla)
}

fn build_theme(raw: RawTheme) -> Theme {
    let appearance = match raw.appearance {
        theme_file::Appearance::Light => Appearance::Light,
        theme_file::Appearance::Dark => Appearance::Dark,
    };
    let base = defaults(appearance);
    let s = &raw.style;
    let c = |key: &str, default: Hsla| color(s, key).unwrap_or(default);
    let colors = ThemeColors {
        background: c("background", base.0.background),
        surface_background: c("surface.background", base.0.surface_background),
        elevated_surface_background: c(
            "elevated_surface.background",
            base.0.elevated_surface_background,
        ),
        panel_background: c("panel.background", base.0.panel_background),
        title_bar_background: c("title_bar.background", base.0.title_bar_background),
        editor_background: c("editor.background", base.0.editor_background),
        border: c("border", base.0.border),
        border_focused: c("border.focused", base.0.border_focused),
        border_strong: c("border.strong", base.0.border_strong),
        text_on_accent: color(s, "text.on_accent").unwrap_or_else(|| {
            let fill = c("element.background", base.0.element_background);
            readable_on(
                fill,
                c("text", base.0.text),
                c("background", base.0.background),
            )
        }),
        accent_soft: c("accent.soft", base.0.accent_soft),
        element_hover: c("element.hover", base.0.element_hover),
        element_background: c("element.background", base.0.element_background),
        element_selected: c("element.selected", base.0.element_selected),
        element_active: c("element.active", base.0.element_active),
        text: c("text", base.0.text),
        text_muted: c("text.muted", base.0.text_muted),
        text_accent: c("text.accent", base.0.text_accent),
        editor_document_highlight_read_background: c(
            "editor.document_highlight.read_background",
            base.0.editor_document_highlight_read_background,
        ),
        scrollbar_thumb: c("scrollbar.thumb.background", base.0.scrollbar_thumb),
        scrollbar_thumb_hover: c(
            "scrollbar.thumb.hover_background",
            base.0.scrollbar_thumb_hover,
        ),
        opacity: opacities(s),
    };
    let status = StatusColors {
        success: c("success", base.1.success),
        warning: c("warning", base.1.warning),
        error: c("error", base.1.error),
        info: c("info", base.1.info),
        info_soft: c("info.background", base.1.info_soft),
    };
    // The `syntax` block sits beside `parla`, so the overrides are built even
    // when a theme has no `parla` object (a file written for another editor).
    let no_parla = Map::new();
    let t = raw
        .style
        .get("parla")
        .and_then(Value::as_object)
        .unwrap_or(&no_parla);
    let syntax = Syntax::read(s);
    let code = |class| syntax.get(class).color;
    let parla = ParlaOverrides {
        syntax,
        sidebar_background: color(t, "sidebar_background"),
        sidebar_text: color(t, "sidebar_text"),
        sidebar_active: color(t, "sidebar_active"),
        message_mention_background: color(t, "message_mention_background"),
        mention_background: color(t, "mention_background"),
        presence_active: color(t, "presence_active"),
        presence_away: color(t, "presence_away"),
        avatar_text: color(t, "avatar_text"),
        switch_thumb: color(t, "switch_thumb"),
        danger_text: color(t, "danger_text"),
        warning_text: color(t, "warning_text"),
        sidebar_rail: color(t, "sidebar_rail"),
        sidebar_border: color(t, "sidebar_border"),
        sidebar_hover: color(t, "sidebar_hover"),
        sidebar_muted: color(t, "sidebar_muted"),
        sidebar_text_strong: color(t, "sidebar_text_strong"),
        signal: color(t, "signal"),
        signal_text: color(t, "signal_text"),
        signal_soft: color(t, "signal_soft"),
        text_subtle: color(t, "text_subtle"),
        mention_text: color(t, "mention_text"),
        accent_soft_text: color(t, "accent_soft_text"),
        on_success: color(t, "on_success"),
        border_subtle: color(t, "border_subtle"),
        success_soft: color(t, "success_soft"),
        warning_soft: color(t, "warning_soft"),
        danger_soft: color(t, "danger_soft"),
        info: color(t, "info"),
        info_soft: color(t, "info_soft"),
        border_control: color(t, "border_control"),
        bg_sunken: color(t, "bg_sunken"),
        bg_overlay: color(t, "bg_overlay"),
        bg_broadcast: color(t, "bg_broadcast"),
        bg_skeleton: color(t, "bg_skeleton"),
        chart: CHART_KEYS.map(|k| color(t, k.trim_start_matches("parla."))),
        code_text: color(t, "code_text"),
        code_border: color(t, "code_border"),
        viewer_bg: color(t, "viewer_bg"),
        viewer_stage: color(t, "viewer_stage"),
        viewer_text: color(t, "viewer_text"),
        viewer_muted: color(t, "viewer_muted"),
        viewer_border: color(t, "viewer_border"),
        viewer_control_hover: color(t, "viewer_control_hover"),
        viewer_nav_bg: color(t, "viewer_nav_bg"),
        viewer_focus: color(t, "viewer_focus"),
        viewer_paper: color(t, "viewer_paper"),
        viewer_paper_selection: color(t, "viewer_paper_selection"),
        viewer_paper_focus: color(t, "viewer_paper_focus"),
        code_keyword: code(SyntaxClass::Keyword),
        code_string: code(SyntaxClass::String),
        code_function: code(SyntaxClass::Function),
        code_comment: code(SyntaxClass::Comment),
        code_number: code(SyntaxClass::Number),
        code_type: code(SyntaxClass::Type),
        logo_background: color(t, "logo.background"),
        logo_bubble: color(t, "logo.bubble"),
        logo_rim: color(t, "logo.rim"),
        logo_accent_1: color(t, "logo.accent_1"),
        logo_accent_2: color(t, "logo.accent_2"),
        logo_accent_3: color(t, "logo.accent_3"),
        selection_background: color(t, "selection_background"),
        scrollbar_thumb: color(t, "scrollbar_thumb"),
        scrollbar_thumb_hover: color(t, "scrollbar_thumb_hover"),
        scrollbar_track: color(t, "scrollbar_track"),
        danger_hover: color(t, "danger_hover"),
        danger_soft_hover: color(t, "danger_soft_hover"),
        success_hover: color(t, "success_hover"),
        link_hover: color(t, "link_hover"),
        call_ring_inner: color(t, "call_ring_inner"),
        call_ring_outer: color(t, "call_ring_outer"),
        on_accent_divider: color(t, "on_accent_divider"),
        titlebar_control_background: color(t, "titlebar_control_background"),
        call_mark_background: color(t, "call_mark_background"),
        clip_thumb_glow: color(t, "clip_thumb_glow"),
        marker: color(t, "marker"),
        accents: accents(s),
        avatar_saturation: number(t, "avatar_saturation"),
        avatar_lightness: number(t, "avatar_lightness"),
    };
    Theme::new(raw.name.into(), appearance, colors, status, parla)
        .with_typography(Typography::parse(&raw.style))
        .with_motion(ThemeMotion::parse(&raw.style))
        .with_sizes(Sizes::parse(&raw.style))
        .with_depth(Depth::parse(&raw.style))
        .with_radii(Radii::parse(&raw.style))
}

/// The keys of a chart's series colours, in series order.
const CHART_KEYS: [&str; 8] = [
    "parla.chart_1",
    "parla.chart_2",
    "parla.chart_3",
    "parla.chart_4",
    "parla.chart_5",
    "parla.chart_6",
    "parla.chart_7",
    "parla.chart_8",
];

/// Every colour key a theme file can set, with `theme`'s value: the interface
/// keys (`surface.background`), the status keys (`success`), the resolved chat
/// tokens (`parla.sidebar_text`, `parla.logo.bubble`) and the syntax classes
/// (`syntax.keyword`). [`to_family_json`] writes exactly these keys.
pub fn color_entries(theme: &Theme) -> Vec<(&'static str, Hsla)> {
    let c = theme.colors();
    let s = theme.status();
    let t = theme.tokens();
    [
        ("background", c.background),
        ("surface.background", c.surface_background),
        ("elevated_surface.background", c.elevated_surface_background),
        ("panel.background", c.panel_background),
        ("title_bar.background", c.title_bar_background),
        ("editor.background", c.editor_background),
        ("border", c.border),
        ("border.focused", c.border_focused),
        ("border.strong", c.border_strong),
        ("text.on_accent", c.text_on_accent),
        ("accent.soft", c.accent_soft),
        ("element.hover", c.element_hover),
        ("element.background", c.element_background),
        ("element.selected", c.element_selected),
        ("element.active", c.element_active),
        ("text", c.text),
        ("text.muted", c.text_muted),
        ("text.accent", c.text_accent),
        (
            "editor.document_highlight.read_background",
            c.editor_document_highlight_read_background,
        ),
        ("scrollbar.thumb.background", c.scrollbar_thumb),
        ("scrollbar.thumb.hover_background", c.scrollbar_thumb_hover),
        ("success", s.success),
        ("warning", s.warning),
        ("error", s.error),
        ("info", s.info),
        ("info.background", s.info_soft),
        ("parla.sidebar_background", t.sidebar_background),
        ("parla.sidebar_text", t.sidebar_text),
        ("parla.sidebar_active", t.sidebar_active),
        (
            "parla.message_mention_background",
            t.message_mention_background,
        ),
        ("parla.mention_background", t.mention_background),
        ("parla.presence_active", t.presence_active),
        ("parla.presence_away", t.presence_away),
        ("parla.avatar_text", t.avatar_text),
        ("parla.switch_thumb", t.switch_thumb),
        ("parla.danger_text", t.danger_text),
        ("parla.warning_text", t.warning_text),
        ("parla.sidebar_rail", t.sidebar_rail),
        ("parla.sidebar_border", t.sidebar_border),
        ("parla.sidebar_hover", t.sidebar_hover),
        ("parla.sidebar_muted", t.sidebar_muted),
        ("parla.sidebar_text_strong", t.sidebar_text_strong),
        ("parla.signal", t.signal),
        ("parla.signal_text", t.signal_text),
        ("parla.signal_soft", t.signal_soft),
        ("parla.text_subtle", t.text_subtle),
        ("parla.mention_text", t.mention_text),
        ("parla.accent_soft_text", t.accent_soft_text),
        ("parla.border_subtle", t.border_subtle),
        ("parla.success_soft", t.success_soft),
        ("parla.on_success", t.on_success),
        ("parla.warning_soft", t.warning_soft),
        ("parla.danger_soft", t.danger_soft),
        ("parla.info", t.info),
        ("parla.info_soft", t.info_soft),
        ("parla.border_control", t.border_control),
        ("parla.bg_sunken", t.bg_sunken),
        ("parla.bg_overlay", t.bg_overlay),
        ("parla.bg_broadcast", t.bg_broadcast),
        ("parla.bg_skeleton", t.bg_skeleton),
        ("parla.code_text", t.code_text),
        ("parla.code_border", t.code_border),
        ("parla.viewer_bg", t.viewer_bg),
        ("parla.viewer_stage", t.viewer_stage),
        ("parla.viewer_text", t.viewer_text),
        ("parla.viewer_muted", t.viewer_muted),
        ("parla.viewer_border", t.viewer_border),
        ("parla.viewer_control_hover", t.viewer_control_hover),
        ("parla.viewer_nav_bg", t.viewer_nav_bg),
        ("parla.viewer_focus", t.viewer_focus),
        ("parla.viewer_paper", t.viewer_paper),
        ("parla.viewer_paper_selection", t.viewer_paper_selection),
        ("parla.viewer_paper_focus", t.viewer_paper_focus),
        ("parla.selection_background", t.selection_background),
        ("parla.scrollbar_thumb", t.scrollbar_thumb),
        ("parla.scrollbar_thumb_hover", t.scrollbar_thumb_hover),
        ("parla.scrollbar_track", t.scrollbar_track),
        ("parla.danger_hover", t.danger_hover),
        ("parla.danger_soft_hover", t.danger_soft_hover),
        ("parla.success_hover", t.success_hover),
        ("parla.link_hover", t.link_hover),
        ("parla.call_ring_inner", t.call_ring_inner),
        ("parla.call_ring_outer", t.call_ring_outer),
        ("parla.on_accent_divider", t.on_accent_divider),
        (
            "parla.titlebar_control_background",
            t.titlebar_control_background,
        ),
        ("parla.call_mark_background", t.call_mark_background),
        ("parla.clip_thumb_glow", t.clip_thumb_glow),
        ("parla.marker", t.marker),
        ("parla.logo.background", t.logo.background),
        ("parla.logo.bubble", t.logo.bubble),
        ("parla.logo.rim", t.logo.rim),
        ("parla.logo.accent_1", t.logo.accent_1),
        ("parla.logo.accent_2", t.logo.accent_2),
        ("parla.logo.accent_3", t.logo.accent_3),
        ("syntax.keyword", t.code_keyword),
        ("syntax.string", t.code_string),
        ("syntax.function", t.code_function),
        ("syntax.comment", t.code_comment),
        ("syntax.number", t.code_number),
        ("syntax.type", t.code_type),
    ]
    .into_iter()
    .chain(CHART_KEYS.into_iter().zip(t.chart))
    // The other classes draw in the text colour until a theme sets them.
    .chain(SyntaxClass::ALL[6..].iter().map(|&class| {
        let set = t.syntax.get(class).color;
        (class.key(), set.unwrap_or(c.text))
    }))
    .collect()
}

/// `c` as `#rrggbb`, or `#rrggbbaa` when it is not opaque.
pub fn to_hex(c: Hsla) -> String {
    let c = hsla_to_rgba(c);
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = b(c.a);
    if a == 255 {
        format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
    } else {
        format!("#{:02x}{:02x}{:02x}{a:02x}", b(c.r), b(c.g), b(c.b))
    }
}

/// Whether `theme`'s file sets a colour of [`FOLLOWS_BASE`].
type IsSet = fn(&ParlaOverrides) -> bool;

/// The keys whose unset value follows another colour of the theme.
/// [`to_family_json`] writes one only when the source theme sets it or it is
/// edited, so an unset one keeps following. A new key of this kind joins by
/// being listed here; `opacity` strengths are written only when set anyway.
const FOLLOWS_BASE: &[(&str, IsSet)] = &[
    ("parla.on_success", |o| o.on_success.is_some()),
    ("parla.selection_background", |o| {
        o.selection_background.is_some()
    }),
    ("parla.scrollbar_thumb", |o| o.scrollbar_thumb.is_some()),
    ("parla.scrollbar_thumb_hover", |o| {
        o.scrollbar_thumb_hover.is_some()
    }),
    ("parla.scrollbar_track", |o| o.scrollbar_track.is_some()),
    ("parla.danger_hover", |o| o.danger_hover.is_some()),
    ("parla.danger_soft_hover", |o| o.danger_soft_hover.is_some()),
    ("parla.success_hover", |o| o.success_hover.is_some()),
    ("parla.link_hover", |o| o.link_hover.is_some()),
    ("parla.call_ring_inner", |o| o.call_ring_inner.is_some()),
    ("parla.call_ring_outer", |o| o.call_ring_outer.is_some()),
    ("parla.on_accent_divider", |o| o.on_accent_divider.is_some()),
    ("parla.titlebar_control_background", |o| {
        o.titlebar_control_background.is_some()
    }),
    ("parla.call_mark_background", |o| {
        o.call_mark_background.is_some()
    }),
    ("parla.clip_thumb_glow", |o| o.clip_thumb_glow.is_some()),
    ("parla.marker", |o| o.marker.is_some()),
];

/// Whether `key` is unset in `theme` and follows another of its colours: a key
/// of [`FOLLOWS_BASE`], or a syntax class past the first six, which follows the
/// text colour.
pub fn follows_base(theme: &Theme, key: &str) -> bool {
    let own = theme.parla_overrides();
    FOLLOWS_BASE.iter().any(|(k, set)| *k == key && !set(&own))
        || SyntaxClass::ALL[6..]
            .iter()
            .any(|&c| c.key() == key && own.syntax.get(c).color.is_none())
}

/// The [`color_entries`] of `theme` as they read once saved with `edits`: an
/// unset, unedited key of [`FOLLOWS_BASE`] takes its value from the edited
/// colours.
pub fn drafted_entries(theme: &Theme, edits: &[(&str, Hsla)]) -> Vec<(&'static str, Hsla)> {
    let json = to_family_json(theme, "draft", edits);
    let saved = parse_family(json.as_bytes())
        .ok()
        .and_then(|t| t.into_iter().next());
    color_entries(saved.as_ref().unwrap_or(theme))
}

/// A theme-family file holding one theme named `name`: every key of
/// [`color_entries`] with `theme`'s value, or the value in `edits` for that key,
/// plus the `accents.*` and avatar keys the theme sets, so the file needs no
/// fallback. The exception is an unset, unedited key that [`follows_base`],
/// which is left out. One key per line, in [`color_entries`] order.
pub fn to_family_json(theme: &Theme, name: &str, edits: &[(&str, Hsla)]) -> String {
    let quoted = serde_json::to_string(name).unwrap_or_else(|_| "\"\"".into());
    let appearance = match theme.appearance {
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    let value = |key: &str, v: Hsla| {
        let v = edits
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map_or(v, |(_, e)| *e);
        to_hex(v)
    };
    let entries = color_entries(theme);
    let mut style = Vec::new();
    let mut parla = Vec::new();
    for (key, v) in &entries {
        let edited = edits.iter().any(|(k, _)| k == key);
        if !edited && follows_base(theme, key) {
            continue;
        }
        let hex = value(key, *v);
        if let Some(rest) = key.strip_prefix("parla.") {
            parla.push(format!("          \"{rest}\": \"{hex}\""));
        } else if !key.starts_with("syntax.") {
            style.push(format!("        \"{key}\": \"{hex}\""));
        }
    }
    let (accent_style, avatar) = set_accents(&theme.parla_overrides());
    style.extend(accent_style);
    parla.extend(avatar);
    let values = theme.typography().entries().into_iter();
    let values = values.chain(theme.sizes().entries());
    let values = values.chain(theme.radii().entries());
    let values = values.chain(theme.depth().entries());
    for (key, v) in values.chain(theme.motion().entries()) {
        style.push(format!("        \"{key}\": {v}"));
    }
    style.push(format!(
        "        \"parla\": {{\n{}\n        }}",
        parla.join(",\n")
    ));
    let styles = theme.tokens().syntax;
    let syntax = styles.lines(|class| {
        let key = class.key();
        // A following class is written only when it is edited.
        let follows = follows_base(theme, key) && !edits.iter().any(|(k, _)| *k == key);
        let (_, v) = entries.iter().find(|(k, _)| *k == key)?;
        (!follows).then(|| value(key, *v))
    });
    style.push(format!(
        "        \"syntax\": {{\n{}\n        }}",
        syntax.join(",\n")
    ));
    let opacity: Vec<String> = opacity_entries(&theme.colors().opacity)
        .map(|(k, v)| format!("          \"{k}\": {v}"))
        .collect();
    if !opacity.is_empty() {
        style.push(format!(
            "        \"opacity\": {{\n{}\n        }}",
            opacity.join(",\n")
        ));
    }
    format!(
        "{{\n  \"name\": {quoted},\n  \"themes\": [\n    {{\n      \"name\": {quoted},\n      \"appearance\": \"{appearance}\",\n      \"style\": {{\n{}\n      }}\n    }}\n  ]\n}}\n",
        style.join(",\n")
    )
}

/// WCAG relative luminance of `c` (alpha ignored).
fn luminance(c: Hsla) -> f32 {
    let c = hsla_to_rgba(c);
    let lin = |v: f32| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG contrast ratio between two colours (1 to 21), alpha ignored.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Whichever of `a` and `b` has the higher contrast ratio against `fill`.
pub fn readable_on(fill: Hsla, a: Hsla, b: Hsla) -> Hsla {
    if contrast(fill, a) >= contrast(fill, b) {
        a
    } else {
        b
    }
}

fn hex(rgba: u32) -> Hsla {
    rgb_to_hsla(gpui::rgba(rgba))
}

/// Colours a theme file falls back to for keys it does not set.
fn defaults(appearance: Appearance) -> (ThemeColors, StatusColors) {
    match appearance {
        Appearance::Light => (
            ThemeColors {
                background: hex(0xf7f4ecff),
                surface_background: hex(0xefebe0ff),
                elevated_surface_background: hex(0xfffdf8ff),
                panel_background: hex(0xece7dbff),
                title_bar_background: hex(0xece7dbff),
                editor_background: hex(0xf7f4ecff),
                border: hex(0xd3ccbcff),
                border_focused: hex(0x1d7a74ff),
                border_strong: hex(0xb9b2a0ff),
                text_on_accent: hex(0xffffffff),
                accent_soft: hex(0xc6dedcff),
                element_hover: hex(0xece7dbff),
                element_background: hex(0xe6e0d2ff),
                element_selected: hex(0xc6dedcff),
                element_active: hex(0xdcd5c4ff),
                text: hex(0x27231dff),
                text_muted: hex(0x6b6558ff),
                text_accent: hex(0x1d7a74ff),
                editor_document_highlight_read_background: hex(0xf6e3a066),
                scrollbar_thumb: hex(0x27231d59),
                scrollbar_thumb_hover: hex(0x27231d8c),
                opacity: Opacities::default(),
            },
            StatusColors {
                success: hex(0x2e8b57ff),
                warning: hex(0xb7791fff),
                error: hex(0xc0392bff),
                info: hex(0x4f4c99ff),
                info_soft: hex(0xe8e7f5ff),
            },
        ),
        Appearance::Dark => (
            ThemeColors {
                background: hex(0x1d1a17ff),
                surface_background: hex(0x24201cff),
                elevated_surface_background: hex(0x2b2621ff),
                panel_background: hex(0x161412ff),
                title_bar_background: hex(0x161412ff),
                editor_background: hex(0x1d1a17ff),
                border: hex(0x3a342dff),
                border_focused: hex(0xf08a4bff),
                border_strong: hex(0x4f483fff),
                text_on_accent: hex(0x000000ff),
                accent_soft: hex(0x5a3a26ff),
                element_hover: hex(0x2b2621ff),
                element_background: hex(0x2e2924ff),
                element_selected: hex(0x5a3a26ff),
                element_active: hex(0x3a342dff),
                text: hex(0xece6dbff),
                text_muted: hex(0xa39b8cff),
                text_accent: hex(0xf08a4bff),
                editor_document_highlight_read_background: hex(0xf08a4b2e),
                scrollbar_thumb: hex(0xece6db59),
                scrollbar_thumb_hover: hex(0xece6db8c),
                opacity: Opacities::default(),
            },
            StatusColors {
                success: hex(0x6fc08aff),
                warning: hex(0xe0b04aff),
                error: hex(0xe5655aff),
                info: hex(0xa9a6e8ff),
                info_soft: hex(0x4f4c9940),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(style: &str, appearance: &str) -> Theme {
        let json = format!(
            r#"{{ "name": "F", "themes": [
                {{ "name": "T", "appearance": "{appearance}", "style": {style} }} ] }}"#
        );
        parse_family(json.as_bytes()).unwrap().remove(0)
    }

    #[test]
    fn element_hover_is_read_and_falls_back() {
        let t = one(r##"{ "element.hover": "#112233" }"##, "light");
        assert_eq!(t.colors().element_hover, hex(0x112233ff));
        let t = one("{}", "light");
        assert_eq!(t.colors().element_hover, hex(0xece7dbff));
    }

    #[test]
    fn info_is_read_from_the_theme() {
        let t = one(r##"{ "info": "#112233" }"##, "light");
        assert_eq!(t.status().info, hex(0x112233ff));
    }

    #[test]
    fn dotted_keys_map_to_fields() {
        let t = one(
            r##"{ "element.selected": "#ff0000", "text.muted": "#00ff0080", "error": "#0000ff" }"##,
            "dark",
        );
        assert_eq!(t.colors().element_selected, hex(0xff0000ff));
        assert_eq!(t.colors().text_muted, hex(0x00ff0080));
        assert_eq!(t.status().error, hex(0x0000ffff));
    }

    #[test]
    fn text_on_a_yellow_accent_in_a_dark_theme_is_dark() {
        // Dark theme: light text, dark background; a yellow fill needs the dark one.
        let t = one(
            r##"{ "element.background": "#ffd400", "text": "#ece6db", "background": "#121215" }"##,
            "dark",
        );
        assert_eq!(t.colors().text_on_accent, hex(0x121215ff));
        let set = one(r##"{ "text.on_accent": "#112233" }"##, "dark");
        assert_eq!(set.colors().text_on_accent, hex(0x112233ff));
    }

    #[test]
    fn focus_ring_reads_border_focused() {
        let t = one(r##"{ "border.focused": "#ff0000" }"##, "dark");
        assert_eq!(t.colors().border_focused, hex(0xff0000ff));
        let d = one("{}", "dark");
        assert_eq!(d.colors().border_focused, hex(0xf08a4bff));
    }

    #[test]
    fn short_hex_forms_parse() {
        assert_eq!(parse_color("#f00"), Some(hex(0xff0000ff)));
        assert_eq!(parse_color("#f008"), Some(hex(0xff000088)));
        assert_eq!(parse_color("#ff0000"), Some(hex(0xff0000ff)));
        assert_eq!(parse_color("ff0000"), None);
        assert_eq!(parse_color("#ff00"), Some(hex(0xffff0000)));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#gggggg"), None);
    }

    #[test]
    fn bad_colours_and_unknown_keys_are_dropped() {
        let t = one(
            r##"{ "border": "nope", "text": 5, "players": [1], "syntax": {"a": 1}, "x.y": "#fff" }"##,
            "light",
        );
        assert_eq!(t.colors().border, defaults(Appearance::Light).0.border);
        assert_eq!(t.colors().text, defaults(Appearance::Light).0.text);
    }

    #[test]
    fn comments_and_trailing_commas_parse() {
        let t = one(
            r##"{ // c
            "background": "#102030", }"##,
            "dark",
        );
        assert_eq!(t.colors().background, hex(0x102030ff));
    }

    fn builtins() -> Vec<Theme> {
        let mut all = parse_family(include_bytes!("../../../../assets/themes/parla.json")).unwrap();
        all.extend(
            parse_family(include_bytes!(
                "../../../../assets/themes/parla-high-contrast.json"
            ))
            .unwrap(),
        );
        all
    }

    #[test]
    fn a_fork_of_every_built_in_reads_back_the_same_colours() {
        for theme in builtins() {
            let json = to_family_json(&theme, "Fork", &[]);
            let back = parse_family(json.as_bytes()).unwrap().remove(0);
            assert_eq!(back.name.as_ref(), "Fork");
            assert_eq!(back.appearance, theme.appearance);
            let want = color_entries(&theme);
            let got = color_entries(&back);
            assert_eq!(want.len(), got.len());
            for ((key, a), (key_b, b)) in want.iter().zip(&got) {
                assert_eq!(key, key_b);
                assert_eq!(to_hex(*a), to_hex(*b), "{} {key}", theme.name);
            }
            // Every other key is written, so nothing is left to the fallbacks.
            for (key, _) in want.iter().filter(|(key, _)| !follows_base(&theme, key)) {
                let leaf = key.rsplit_once('.').map_or(*key, |(_, l)| l);
                assert!(json.contains(leaf), "{key} missing");
            }
        }
    }

    #[test]
    fn a_fork_applies_its_edits() {
        let theme = builtins().remove(0);
        let red = hex(0xff0000ff);
        let json = to_family_json(
            &theme,
            "Mine",
            &[("parla.sidebar_background", red), ("text.muted", red)],
        );
        let back = parse_family(json.as_bytes()).unwrap().remove(0);
        assert_eq!(back.tokens().sidebar_background, red);
        assert_eq!(back.colors().text_muted, red);
        assert_eq!(back.colors().text, theme.colors().text);
    }

    #[test]
    fn hex_text_is_rrggbb_or_rrggbbaa() {
        assert_eq!(to_hex(hex(0x2e2a66ff)), "#2e2a66");
        assert_eq!(to_hex(hex(0x2e2a6680)), "#2e2a6680");
    }

    #[test]
    fn contrast_of_black_on_white_is_21() {
        assert!((contrast(hex(0x000000ff), hex(0xffffffff)) - 21.0).abs() < 0.01);
    }

    #[test]
    fn parla_object_is_kept() {
        let t = one(
            r##"{ "parla": { "sidebar_text": "#010203", "presence_away": "bad" } }"##,
            "dark",
        );
        // The good token is kept; the bad one falls back to the derived value.
        assert_eq!(t.tokens().sidebar_text, hex(0x010203ff));
        let plain = one("{}", "dark");
        assert_eq!(t.tokens().presence_away, plain.tokens().presence_away);
    }

    #[test]
    fn unset_state_colours_derive_from_todays_values() {
        for appearance in ["light", "dark"] {
            let t = one("{}", appearance);
            let (c, s, k) = (*t.colors(), *t.status(), t.tokens());
            assert_eq!(k.selection_background, c.text_accent.opacity(0.3));
            assert_eq!(k.scrollbar_thumb, c.scrollbar_thumb);
            assert_eq!(k.scrollbar_thumb_hover, c.scrollbar_thumb_hover);
            assert_eq!(k.scrollbar_track, gpui::transparent_black());
            assert_eq!(k.danger_hover, s.error.opacity(0.9));
            assert_eq!(k.danger_soft_hover, s.error.opacity(0.24));
            assert_eq!(k.success_hover, s.success.opacity(0.9));
            assert_eq!(k.link_hover, c.text_accent.opacity(0.9));
            assert_eq!(k.call_ring_inner, k.presence_active.opacity(0.55));
            assert_eq!(k.call_ring_outer, k.presence_active.opacity(0.22));
            assert_eq!(k.on_accent_divider, c.text_on_accent.opacity(0.22));
            assert_eq!(
                k.titlebar_control_background,
                k.sidebar_text_strong.opacity(0.08)
            );
            assert_eq!(k.call_mark_background, k.presence_active.opacity(0.16));
            assert_eq!(k.clip_thumb_glow, c.text_accent.opacity(0.4));
            assert_eq!(k.marker, k.text_subtle.opacity(0.5));
            assert_eq!(c.opacity, Opacities::default());
        }
    }

    #[test]
    fn state_colours_are_read_from_parla() {
        let t = one(
            r##"{ "scrollbar.thumb.background": "#010101", "parla": {
                "selection_background": "#110000", "scrollbar_thumb": "#120000",
                "scrollbar_thumb_hover": "#130000", "scrollbar_track": "#140000",
                "danger_hover": "#150000", "danger_soft_hover": "#160000",
                "success_hover": "#170000", "link_hover": "#180000",
                "call_ring_inner": "#190000", "call_ring_outer": "#1a0000",
                "on_accent_divider": "#1b0000", "titlebar_control_background": "#1c0000",
                "call_mark_background": "#1d0000", "clip_thumb_glow": "#1e0000",
                "marker": "#1f0000" } }"##,
            "dark",
        );
        let k = t.tokens();
        let got = [
            k.selection_background,
            k.scrollbar_thumb,
            k.scrollbar_thumb_hover,
            k.scrollbar_track,
            k.danger_hover,
            k.danger_soft_hover,
            k.success_hover,
            k.link_hover,
            k.call_ring_inner,
            k.call_ring_outer,
            k.on_accent_divider,
            k.titlebar_control_background,
            k.call_mark_background,
            k.clip_thumb_glow,
            k.marker,
        ];
        for (i, colour) in got.iter().enumerate() {
            assert_eq!(*colour, hex(((0x11 + i as u32) << 24) | 0xff), "{i}");
        }
    }

    #[test]
    fn a_hover_or_mark_colour_is_custom_only_when_it_differs_from_the_default() {
        let red = hex(0xff0000ff);
        let plain = one("{}", "light");
        let fork = parse_family(to_family_json(&plain, "Fork", &[]).as_bytes())
            .unwrap()
            .remove(0);
        for theme in [&plain, &fork] {
            let k = theme.tokens();
            assert_eq!(k.custom_success_hover(), None);
            assert_eq!(k.custom_danger_hover(), None);
            assert_eq!(k.call_mark(red), red.opacity(0.16));
            assert_eq!(k.clip_glow(red), red.opacity(0.4));
        }
        let set = one(
            r##"{ "parla": { "success_hover": "#ff0000", "danger_hover": "#ff0000",
                "call_mark_background": "#ff0000", "clip_thumb_glow": "#ff0000" } }"##,
            "light",
        );
        let k = set.tokens();
        assert_eq!(k.custom_success_hover(), Some(red));
        assert_eq!(k.custom_danger_hover(), Some(red));
        assert_eq!(k.call_mark(hex(0x00ff00ff)), red);
        assert_eq!(k.clip_glow(hex(0x00ff00ff)), red);
    }

    #[test]
    fn opacities_are_read_clamped_and_kept_by_a_fork() {
        let style = r##"{ "opacity": { "disabled": 0.7, "pending": 2, "done": -1,
            "receded": 0.2, "inactive": "x", "elsewhere": 0.25, "typing-rest": 0.1 } }"##;
        let want = Opacities {
            disabled: Some(0.7),
            pending: Some(1.0),
            done: Some(0.0),
            receded: Some(0.2),
            inactive: None,
            elsewhere: Some(0.25),
            typing_rest: Some(0.1),
        };
        let t = one(style, "light");
        assert_eq!(t.colors().opacity, want);
        let fork = to_family_json(&t, "Fork", &[]);
        let back = parse_family(fork.as_bytes()).unwrap().remove(0);
        assert_eq!(back.colors().opacity, want);
        // Nothing set, nothing written.
        assert!(!to_family_json(&one("{}", "light"), "F", &[]).contains("\"opacity\""));
    }
}
