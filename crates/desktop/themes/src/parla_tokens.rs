//! Chat-specific colour tokens: the optional `parla` object in a theme's `style`,
//! falling back to the interface tokens.

use gpui::Hsla;

use crate::color::rgb_to_hsla;
use crate::model::{Appearance, ParlaOverrides, StatusColors, Theme, ThemeColors};
use crate::theme_json::contrast;
use crate::theme_json::to_hex;

/// Colours of the Parla logo (`assets/brand/logo.svg`). `rim` is the outline of
/// the speech bubble; a fully transparent rim means no outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogoTokens {
    pub background: Hsla,
    pub bubble: Hsla,
    pub rim: Hsla,
    pub accent_1: Hsla,
    pub accent_2: Hsla,
    pub accent_3: Hsla,
}

impl LogoTokens {
    /// The logo colours of the light or dark brand artwork.
    pub fn defaults(appearance: Appearance) -> Self {
        let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
        match appearance {
            Appearance::Light => Self {
                background: rgb(0xf8f7f5),
                bubble: rgb(0x211e4c),
                rim: rgb_to_hsla(gpui::rgba(0x0000_0000)),
                accent_1: rgb(0xffa611),
                accent_2: rgb(0xfe6129),
                accent_3: rgb(0xfd3459),
            },
            Appearance::Dark => Self {
                background: rgb(0x121215),
                bubble: rgb(0x211f47),
                rim: rgb(0x3a3a78),
                accent_1: rgb(0xfea604),
                accent_2: rgb(0xf85e22),
                accent_3: rgb(0xfd2e57),
            },
        }
    }
}

/// Parla's values for the `accents.*` keys of one appearance, as `0xRRGGBB`
/// and strengths from 0 to 1.
pub(crate) struct AccentDefaults {
    pub(crate) ember: u32,
    pub(crate) amber: u32,
    pub(crate) coral: u32,
    pub(crate) ink: u32,
    pub(crate) on_light: u32,
    pub(crate) on_dark: u32,
    pub(crate) wash: f32,
    pub(crate) tint: f32,
}

impl AccentDefaults {
    pub(crate) fn of(appearance: Appearance) -> Self {
        let light = appearance == Appearance::Light;
        let pick = |l, d| if light { l } else { d };
        Self {
            ember: pick(0xB83A0F, 0xFE6129),
            amber: pick(0xA15C00, 0xFFA611),
            coral: pick(0xB5163A, 0xFD3459),
            ink: pick(0x4F4C99, 0xADAADB),
            on_light: 0xFFFFFF,
            on_dark: 0x16151F,
            wash: if light { 0.12 } else { 0.16 },
            tint: if light { 0.22 } else { 0.30 },
        }
    }
}

/// The initials avatar fill of `hue` (0 to 1): the theme's saturation and
/// lightness, else Parla's (darker in the built-in high contrast themes).
pub(crate) fn avatar_colour(
    hue: f32,
    saturation: Option<f32>,
    lightness: Option<f32>,
    high_contrast: bool,
) -> Hsla {
    let default = if high_contrast {
        domain::AVATAR_LIGHTNESS_HIGH_CONTRAST
    } else {
        domain::AVATAR_LIGHTNESS
    };
    gpui::hsla(
        hue,
        saturation.unwrap_or(domain::AVATAR_SATURATION),
        lightness.unwrap_or(default),
        1.0,
    )
}

/// Black or white, whichever reads better on the worst of `fills`; on a single
/// fill one of them always reaches 4.5:1.
pub(crate) fn black_or_white(fills: &[Hsla]) -> Hsla {
    let worst = |c: Hsla| {
        fills
            .iter()
            .map(|f| contrast(c, *f))
            .fold(f32::MAX, f32::min)
    };
    if worst(gpui::black()) >= worst(gpui::white()) {
        gpui::black()
    } else {
        gpui::white()
    }
}

/// What a translucent window background of a theme is judged over.
pub(crate) fn backdrop(appearance: Appearance) -> Hsla {
    match appearance {
        Appearance::Light => gpui::white(),
        Appearance::Dark => gpui::black(),
    }
}

/// Chat colours resolved for one theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParlaTokens {
    pub sidebar_background: Hsla,
    pub sidebar_text: Hsla,
    pub sidebar_active: Hsla,
    pub message_mention_background: Hsla,
    /// Background of an @mention chip (`mention.bg`).
    pub mention_background: Hsla,
    pub presence_active: Hsla,
    pub presence_away: Hsla,
    /// Text on a workspace avatar whose colour is computed from its name.
    pub avatar_text: Hsla,
    /// Thumb of a switch, on and off (`switch.thumb`).
    pub switch_thumb: Hsla,
    /// Text on a danger-coloured badge.
    pub danger_text: Hsla,
    /// Text on a warning-coloured badge.
    pub warning_text: Hsla,
    pub logo: LogoTokens,
    /// Workspace rail background.
    pub sidebar_rail: Hsla,
    /// Hairlines on the sidebar and rail.
    pub sidebar_border: Hsla,
    /// Hovered sidebar row.
    pub sidebar_hover: Hsla,
    /// Muted sidebar text and icons.
    pub sidebar_muted: Hsla,
    /// Active and unread sidebar text.
    pub sidebar_text_strong: Hsla,
    /// The signal colour: active marks, the new-messages line.
    pub signal: Hsla,
    /// Signal-coloured text on the surface.
    pub signal_text: Hsla,
    /// Soft signal ground: image file badges.
    pub signal_soft: Hsla,
    /// Subtle text: timestamps, hints.
    pub text_subtle: Hsla,
    /// Text of an @mention chip.
    pub mention_text: Hsla,
    /// Text on the soft accent ground (`accent.soft`).
    pub accent_soft_text: Hsla,
    /// Text and icons on a `status.success` fill.
    pub on_success: Hsla,
    /// Quiet separators inside a surface.
    pub border_subtle: Hsla,
    /// Soft success ground (an outcome pill); `status.success` text reads on it.
    pub success_soft: Hsla,
    /// Soft warning ground; `status.warning` text reads on it.
    pub warning_soft: Hsla,
    /// Soft danger ground; `status.error` text reads on it.
    pub danger_soft: Hsla,
    /// Informational text and icons (`status.info`).
    pub info: Hsla,
    /// Soft informational ground (`status.info-soft`).
    pub info_soft: Hsla,
    /// Border of a text field or an unticked check box (3:1 on the grounds).
    pub border_control: Hsla,
    /// Sunken ground (`bg.sunken`): the head of a code block.
    pub bg_sunken: Hsla,
    /// Dimmed ground behind a first-run tour spotlight (`bg.overlay`).
    pub bg_overlay: Hsla,
    /// Row of a thread reply also sent to the channel (`bg.broadcast`).
    pub bg_broadcast: Hsla,
    /// Fill of loading placeholders, bars and avatar (`bg.skeleton`).
    pub bg_skeleton: Hsla,
    /// Colours of a chart's series, in order (`chart.1` ... `chart.8`).
    pub chart: [Hsla; 8],
    /// Text of inline code and code blocks (`code.text`).
    pub code_text: Hsla,
    /// Frame of a code block (`code.border`).
    pub code_border: Hsla,
    /// Viewer window ground (header and footer) (`viewer.bg`).
    pub viewer_bg: Hsla,
    /// Ground behind the image (`viewer.stage`).
    pub viewer_stage: Hsla,
    /// Viewer text and active controls (`viewer.text`).
    pub viewer_text: Hsla,
    /// Viewer secondary text and icons (`viewer.muted`).
    pub viewer_muted: Hsla,
    /// Viewer hairlines (`viewer.border`).
    pub viewer_border: Hsla,
    /// Hovered viewer control (`viewer.control-hover`).
    pub viewer_control_hover: Hsla,
    /// Previous and next buttons over the image (`viewer.nav-bg`).
    pub viewer_nav_bg: Hsla,
    /// Focus ring on the viewer's dark surface (`viewer.focus`).
    pub viewer_focus: Hsla,
    /// A document page's own ground, white like the rendered page
    /// (`viewer.paper`).
    pub viewer_paper: Hsla,
    /// Selected text on a document page, which is white in every theme
    /// (`viewer.paper-selection`).
    pub viewer_paper_selection: Hsla,
    /// Focus ring on a document page (`viewer.paper-focus`).
    pub viewer_paper_focus: Hsla,
    /// Syntax colours of code (`code.keyword` ... `code.type`).
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_function: Hsla,
    pub code_comment: Hsla,
    pub code_number: Hsla,
    pub code_type: Hsla,
    /// Selected text in a field or the composer.
    pub selection_background: Hsla,
    /// Scrollbar thumb at rest; `scrollbar.thumb.background` when unset.
    pub scrollbar_thumb: Hsla,
    /// Scrollbar thumb hovered or dragged.
    pub scrollbar_thumb_hover: Hsla,
    /// Scrollbar track.
    pub scrollbar_track: Hsla,
    /// Hovered solid danger button (Leave, Decline).
    pub danger_hover: Hsla,
    /// Hovered soft danger button.
    pub danger_soft_hover: Hsla,
    /// Hovered solid success button (Join, Accept).
    pub success_hover: Hsla,
    /// Border and label of a hovered outline Join button.
    pub link_hover: Hsla,
    /// Inner ring around a caller.
    pub call_ring_inner: Hsla,
    /// Outer ring around a caller.
    pub call_ring_outer: Hsla,
    /// Divider on an accent fill (the Send button).
    pub on_accent_divider: Hsla,
    /// Ground of the title bar buttons.
    pub titlebar_control_background: Hsla,
    /// Ground of the call bar's mark; see [`ParlaTokens::call_mark`].
    pub call_mark_background: Hsla,
    /// Glow of a clip's seek thumb; see [`ParlaTokens::clip_glow`].
    pub clip_thumb_glow: Hsla,
    /// The marker square on the General settings page.
    pub marker: Hsla,
    /// Styles of every syntax class; unset classes keep the default look.
    pub syntax: crate::syntax::Syntax,
    custom: Custom,
}

/// The state colours a theme chose itself, where an unset key draws something
/// its resolved colour cannot say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Custom {
    success_hover: Option<Hsla>,
    danger_hover: Option<Hsla>,
    link_hover: Option<Hsla>,
    call_mark: Option<Hsla>,
    clip_glow: Option<Hsla>,
}

/// Element opacity of a hovered solid button when the theme sets no colour.
pub const HOVER_FADE: f32 = 0.9;
const CALL_MARK_STRENGTH: f32 = 0.16;
const CLIP_GLOW_STRENGTH: f32 = 0.4;

/// `set`, unless it is what `default` would be written as in a theme file: a
/// theme that only spells out the default must look like one without it.
fn chosen(set: Option<Hsla>, default: Hsla) -> Option<Hsla> {
    set.filter(|c| to_hex(*c) != to_hex(default))
}

impl ParlaTokens {
    /// The fill of a hovered success button, when the theme chose one.
    pub fn custom_success_hover(&self) -> Option<Hsla> {
        self.custom.success_hover
    }

    /// The fill of a hovered danger button, when the theme chose one.
    pub fn custom_danger_hover(&self) -> Option<Hsla> {
        self.custom.danger_hover
    }

    /// The colour of a hovered outlined link button, when the theme chose one.
    pub fn custom_link_hover(&self) -> Option<Hsla> {
        self.custom.link_hover
    }

    /// The ground of the call bar's mark, whose colour is `mark`.
    pub fn call_mark(&self, mark: Hsla) -> Hsla {
        self.custom
            .call_mark
            .unwrap_or_else(|| mark.opacity(CALL_MARK_STRENGTH))
    }

    /// The glow of the seek thumb of a clip on a bar whose colour is `accent`.
    pub fn clip_glow(&self, accent: Hsla) -> Hsla {
        self.custom
            .clip_glow
            .unwrap_or_else(|| accent.opacity(CLIP_GLOW_STRENGTH))
    }
}

/// Reads the `parla` extension object of `theme`, falling back to interface tokens:
/// `panel.background`, `text`, `element.selected`,
/// `editor.document_highlight.read_background`, `status.success`, `status.warning`;
/// `avatar_text` and `danger_text` to white, `warning_text` to black.
/// The new chrome keys (`sidebar_rail`, `signal`, `text_subtle`, ...) fall back to the sidebar or interface colours.
/// The `logo.*` keys fall back to the defaults of the theme's appearance.
pub fn parla_tokens(theme: &Theme) -> ParlaTokens {
    theme.tokens()
}

/// Series colours of a theme without `chart_*` keys: Parla's own, told apart by
/// colour-blind readers too, which a theme's few accent colours are not.
fn chart_defaults(appearance: Appearance) -> [Hsla; 8] {
    match appearance {
        Appearance::Light => [
            0x1a63bd, 0xc04a0c, 0x00806a, 0x946200, 0xc23a7a, 0x006b12, 0x5636cf, 0xc02026,
        ],
        Appearance::Dark => [
            0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263,
        ],
    }
    .map(|hex| crate::color::rgb_to_hsla(gpui::rgb(hex)))
}

/// Resolves the tokens once, when a theme is built.
pub(crate) fn resolve(
    appearance: Appearance,
    colors: &ThemeColors,
    status: &StatusColors,
    o: &ParlaOverrides,
) -> ParlaTokens {
    let d = LogoTokens::defaults(appearance);
    let sidebar_background = o.sidebar_background.unwrap_or(colors.panel_background);
    let sidebar_text = o.sidebar_text.unwrap_or(colors.text);
    let sidebar_text_strong = o.sidebar_text_strong.unwrap_or(sidebar_text);
    let presence_active = o.presence_active.unwrap_or(status.success);
    let text_subtle = o.text_subtle.unwrap_or(colors.text_muted);
    let success_hover = status.success.opacity(HOVER_FADE);
    let danger_hover = status.error.opacity(HOVER_FADE);
    let call_mark = presence_active.opacity(CALL_MARK_STRENGTH);
    let clip_glow = colors.text_accent.opacity(CLIP_GLOW_STRENGTH);
    ParlaTokens {
        sidebar_background,
        sidebar_text,
        sidebar_active: o.sidebar_active.unwrap_or(colors.element_selected),
        message_mention_background: o
            .message_mention_background
            .unwrap_or(colors.editor_document_highlight_read_background),
        mention_background: o
            .mention_background
            .unwrap_or(colors.text_accent.opacity(0.14)),
        presence_active,
        presence_away: o.presence_away.unwrap_or(status.warning),
        avatar_text: o.avatar_text.unwrap_or_else(gpui::white),
        switch_thumb: o.switch_thumb.unwrap_or_else(gpui::white),
        danger_text: o.danger_text.unwrap_or_else(gpui::white),
        warning_text: o.warning_text.unwrap_or_else(gpui::black),
        logo: LogoTokens {
            background: o.logo_background.unwrap_or(d.background),
            bubble: o.logo_bubble.unwrap_or(d.bubble),
            rim: o.logo_rim.unwrap_or(d.rim),
            accent_1: o.logo_accent_1.unwrap_or(d.accent_1),
            accent_2: o.logo_accent_2.unwrap_or(d.accent_2),
            accent_3: o.logo_accent_3.unwrap_or(d.accent_3),
        },
        sidebar_rail: o.sidebar_rail.unwrap_or(sidebar_background),
        sidebar_border: o.sidebar_border.unwrap_or(sidebar_text.opacity(0.1)),
        sidebar_hover: o.sidebar_hover.unwrap_or(sidebar_text.opacity(0.07)),
        sidebar_muted: o.sidebar_muted.unwrap_or(sidebar_text.opacity(0.65)),
        sidebar_text_strong,
        signal: o.signal.unwrap_or(colors.text_accent),
        signal_text: o.signal_text.unwrap_or(colors.text_accent),
        signal_soft: o.signal_soft.unwrap_or(colors.text_accent.opacity(0.14)),
        text_subtle,
        mention_text: o.mention_text.unwrap_or(colors.text),
        accent_soft_text: o.accent_soft_text.unwrap_or(colors.text),
        on_success: o.on_success.unwrap_or(colors.text_on_accent),
        border_subtle: o.border_subtle.unwrap_or(colors.border),
        success_soft: o.success_soft.unwrap_or(status.success.opacity(0.14)),
        warning_soft: o.warning_soft.unwrap_or(status.warning.opacity(0.14)),
        danger_soft: o.danger_soft.unwrap_or(status.error.opacity(0.14)),
        info: o.info.unwrap_or(status.info),
        info_soft: o.info_soft.unwrap_or(status.info_soft),
        border_control: o.border_control.unwrap_or(colors.border_strong),
        bg_sunken: o.bg_sunken.unwrap_or(colors.background),
        bg_overlay: o.bg_overlay.unwrap_or(gpui::black().opacity(0.45)),
        bg_broadcast: o.bg_broadcast.unwrap_or(colors.text_accent.opacity(0.06)),
        bg_skeleton: o.bg_skeleton.unwrap_or(colors.border_strong),
        chart: {
            let d = chart_defaults(appearance);
            std::array::from_fn(|i| o.chart[i].unwrap_or(d[i]))
        },
        code_text: o.code_text.unwrap_or(colors.text_accent),
        code_border: o.code_border.unwrap_or(colors.border),
        viewer_bg: o.viewer_bg.unwrap_or(colors.background),
        viewer_stage: o.viewer_stage.unwrap_or(colors.background),
        viewer_text: o.viewer_text.unwrap_or(colors.text),
        viewer_muted: o.viewer_muted.unwrap_or(colors.text_muted),
        viewer_border: o.viewer_border.unwrap_or(colors.border),
        viewer_control_hover: o.viewer_control_hover.unwrap_or(colors.element_hover),
        viewer_nav_bg: o
            .viewer_nav_bg
            .unwrap_or(colors.elevated_surface_background),
        viewer_focus: o.viewer_focus.unwrap_or(colors.border_focused),
        viewer_paper: o.viewer_paper.unwrap_or_else(gpui::white),
        viewer_paper_selection: o.viewer_paper_selection.unwrap_or(colors.element_selected),
        viewer_paper_focus: o.viewer_paper_focus.unwrap_or(colors.border_focused),
        code_keyword: o.code_keyword.unwrap_or(colors.text_accent),
        code_string: o.code_string.unwrap_or(status.success),
        code_function: o.code_function.unwrap_or(colors.text),
        code_comment: o.code_comment.unwrap_or(colors.text_muted),
        code_number: o.code_number.unwrap_or(status.warning),
        code_type: o.code_type.unwrap_or(status.error),
        syntax: o.syntax,
        selection_background: o
            .selection_background
            .unwrap_or_else(|| colors.text_accent.opacity(0.3)),
        scrollbar_thumb: o.scrollbar_thumb.unwrap_or(colors.scrollbar_thumb),
        scrollbar_thumb_hover: o
            .scrollbar_thumb_hover
            .unwrap_or(colors.scrollbar_thumb_hover),
        scrollbar_track: o.scrollbar_track.unwrap_or_else(gpui::transparent_black),
        danger_hover: o.danger_hover.unwrap_or(danger_hover),
        danger_soft_hover: o
            .danger_soft_hover
            .unwrap_or_else(|| status.error.opacity(0.24)),
        success_hover: o.success_hover.unwrap_or(success_hover),
        link_hover: o
            .link_hover
            .unwrap_or_else(|| colors.text_accent.opacity(HOVER_FADE)),
        call_ring_inner: o
            .call_ring_inner
            .unwrap_or_else(|| presence_active.opacity(0.55)),
        call_ring_outer: o
            .call_ring_outer
            .unwrap_or_else(|| presence_active.opacity(0.22)),
        on_accent_divider: o
            .on_accent_divider
            .unwrap_or_else(|| colors.text_on_accent.opacity(0.22)),
        titlebar_control_background: o
            .titlebar_control_background
            .unwrap_or_else(|| sidebar_text_strong.opacity(0.08)),
        call_mark_background: o.call_mark_background.unwrap_or(call_mark),
        clip_thumb_glow: o.clip_thumb_glow.unwrap_or(clip_glow),
        marker: o.marker.unwrap_or_else(|| text_subtle.opacity(0.5)),
        custom: Custom {
            success_hover: chosen(o.success_hover, success_hover),
            danger_hover: chosen(o.danger_hover, danger_hover),
            link_hover: chosen(o.link_hover, colors.text_accent.opacity(HOVER_FADE)),
            call_mark: chosen(o.call_mark_background, call_mark),
            clip_glow: chosen(o.clip_thumb_glow, clip_glow),
        },
    }
}

/// The theme colours the shared controls read, set to the always-dark media
/// viewer's palette, so icon buttons, hover grounds and focus rings drawn on
/// the viewer ground stay visible in a light theme too.
pub fn viewer_colors(colors: &ThemeColors, t: &ParlaTokens) -> ThemeColors {
    let mut c = *colors;
    c.text = t.viewer_text;
    c.text_muted = t.viewer_muted;
    c.element_hover = t.viewer_control_hover;
    c.border = t.viewer_border;
    c.border_focused = t.viewer_focus;
    c.surface_background = t.viewer_bg;
    c
}
