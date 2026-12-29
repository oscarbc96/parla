//! The theme model: the colour tokens Parla draws with, the registry and the active theme.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use gpui::{App, Global, Hsla, SharedString, Subscription};

use crate::depth::Depth;
use crate::motion::ThemeMotion;
use crate::parla_tokens::ParlaTokens;
use crate::radius::Radii;
use crate::sizes::Sizes;
use crate::syntax::Syntax;
use crate::typography::Typography;

/// Whether a theme is light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

/// Strengths a theme file sets in its `opacity` object, 0 to 1. `None` keeps
/// the strength each view draws with.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Opacities {
    pub disabled: Option<f32>,
    pub pending: Option<f32>,
    pub done: Option<f32>,
    pub receded: Option<f32>,
    pub inactive: Option<f32>,
    pub elsewhere: Option<f32>,
    pub typing_rest: Option<f32>,
}

/// Interface colours. Only the tokens Parla uses; the JSON keys use dots
/// (`element.selected`), the fields underscores.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeColors {
    pub background: Hsla,
    pub surface_background: Hsla,
    pub elevated_surface_background: Hsla,
    pub panel_background: Hsla,
    pub title_bar_background: Hsla,
    pub editor_background: Hsla,
    pub border: Hsla,
    /// Keyboard focus ring (`border.focused`).
    pub border_focused: Hsla,
    /// Stronger outline of unticked check boxes and field frames (`border.strong`).
    pub border_strong: Hsla,
    /// Text on an `element_background` fill (`text.on_accent`); when a theme omits
    /// it, the better-contrasting of text and background (WCAG ratio).
    pub text_on_accent: Hsla,
    /// Soft accent wash behind a selected row (`accent.soft`).
    pub accent_soft: Hsla,
    /// Hover wash behind a row or control (`element.hover`).
    pub element_hover: Hsla,
    pub element_background: Hsla,
    pub element_selected: Hsla,
    /// Pressed or raised-menu hover fill (`element.active`); differs from the
    /// raised ground and from `accent_soft` in both Parla themes.
    pub element_active: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_accent: Hsla,
    pub editor_document_highlight_read_background: Hsla,
    /// Scrollbar thumb at rest (`scrollbar.thumb.background`).
    pub scrollbar_thumb: Hsla,
    /// Scrollbar thumb hovered or dragged (`scrollbar.thumb.hover_background`).
    pub scrollbar_thumb_hover: Hsla,
    /// The theme's `opacity` object. Here so every view with colours has it.
    pub opacity: Opacities,
}

/// Status colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusColors {
    pub success: Hsla,
    pub warning: Hsla,
    pub error: Hsla,
    /// Informational text (`status.info`): the MCP READ tag, a notice.
    pub info: Hsla,
    /// Ground behind `info` text (`status.info-soft`).
    pub info_soft: Hsla,
}

/// Chat colours from a theme's optional `parla` object; `None` means "derive from
/// the interface colours" (see [`crate::parla_tokens`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ParlaOverrides {
    pub sidebar_background: Option<Hsla>,
    pub sidebar_text: Option<Hsla>,
    pub sidebar_active: Option<Hsla>,
    pub message_mention_background: Option<Hsla>,
    pub mention_background: Option<Hsla>,
    pub presence_active: Option<Hsla>,
    pub presence_away: Option<Hsla>,
    pub avatar_text: Option<Hsla>,
    pub switch_thumb: Option<Hsla>,
    pub danger_text: Option<Hsla>,
    pub warning_text: Option<Hsla>,
    pub sidebar_rail: Option<Hsla>,
    pub sidebar_border: Option<Hsla>,
    pub sidebar_hover: Option<Hsla>,
    pub sidebar_muted: Option<Hsla>,
    pub sidebar_text_strong: Option<Hsla>,
    pub signal: Option<Hsla>,
    pub signal_text: Option<Hsla>,
    pub signal_soft: Option<Hsla>,
    pub text_subtle: Option<Hsla>,
    pub mention_text: Option<Hsla>,
    pub accent_soft_text: Option<Hsla>,
    pub(crate) on_success: Option<Hsla>,
    pub border_subtle: Option<Hsla>,
    pub success_soft: Option<Hsla>,
    pub warning_soft: Option<Hsla>,
    pub danger_soft: Option<Hsla>,
    pub info: Option<Hsla>,
    pub info_soft: Option<Hsla>,
    pub border_control: Option<Hsla>,
    pub bg_sunken: Option<Hsla>,
    pub bg_overlay: Option<Hsla>,
    pub bg_broadcast: Option<Hsla>,
    pub bg_skeleton: Option<Hsla>,
    pub chart: [Option<Hsla>; 8],
    pub code_text: Option<Hsla>,
    pub code_border: Option<Hsla>,
    pub viewer_bg: Option<Hsla>,
    pub viewer_stage: Option<Hsla>,
    pub viewer_text: Option<Hsla>,
    pub viewer_muted: Option<Hsla>,
    pub viewer_border: Option<Hsla>,
    pub viewer_control_hover: Option<Hsla>,
    pub viewer_nav_bg: Option<Hsla>,
    pub viewer_focus: Option<Hsla>,
    pub viewer_paper: Option<Hsla>,
    pub viewer_paper_selection: Option<Hsla>,
    pub viewer_paper_focus: Option<Hsla>,
    pub code_keyword: Option<Hsla>,
    pub code_string: Option<Hsla>,
    pub code_function: Option<Hsla>,
    pub code_comment: Option<Hsla>,
    pub code_number: Option<Hsla>,
    pub code_type: Option<Hsla>,
    /// The `syntax` block, styles included.
    pub syntax: Syntax,
    pub logo_background: Option<Hsla>,
    pub logo_bubble: Option<Hsla>,
    pub logo_rim: Option<Hsla>,
    pub logo_accent_1: Option<Hsla>,
    pub logo_accent_2: Option<Hsla>,
    pub logo_accent_3: Option<Hsla>,
    pub selection_background: Option<Hsla>,
    pub scrollbar_thumb: Option<Hsla>,
    pub scrollbar_thumb_hover: Option<Hsla>,
    pub scrollbar_track: Option<Hsla>,
    pub danger_hover: Option<Hsla>,
    pub danger_soft_hover: Option<Hsla>,
    pub success_hover: Option<Hsla>,
    pub link_hover: Option<Hsla>,
    pub call_ring_inner: Option<Hsla>,
    pub call_ring_outer: Option<Hsla>,
    pub on_accent_divider: Option<Hsla>,
    pub titlebar_control_background: Option<Hsla>,
    pub call_mark_background: Option<Hsla>,
    pub clip_thumb_glow: Option<Hsla>,
    pub marker: Option<Hsla>,
    pub(crate) accents: Accents,
    pub(crate) avatar_saturation: Option<f32>,
    pub(crate) avatar_lightness: Option<f32>,
}

/// The `accents.*` keys of a theme file; `None` keeps Parla's value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Accents {
    pub(crate) ember: Option<Hsla>,
    pub(crate) amber: Option<Hsla>,
    pub(crate) coral: Option<Hsla>,
    pub(crate) ink: Option<Hsla>,
    pub(crate) on_light: Option<Hsla>,
    pub(crate) on_dark: Option<Hsla>,
    pub(crate) wash: Option<f32>,
    pub(crate) tint: Option<f32>,
}

/// Where a theme comes from: the built-in brand pair, the built-in high
/// contrast pair, or a user (or plugin) theme file, whatever its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Brand,
    HighContrast,
    User,
}

/// One loaded theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: SharedString,
    pub appearance: Appearance,
    kind: ThemeKind,
    colors: ThemeColors,
    status: StatusColors,
    /// Chat tokens resolved once when the theme is built.
    tokens: ParlaTokens,
    parla: ParlaOverrides,
    typography: Typography,
    radii: Radii,
    motion: ThemeMotion,
    sizes: Sizes,
    depth: Depth,
}

impl Theme {
    pub(crate) fn new(
        name: SharedString,
        appearance: Appearance,
        colors: ThemeColors,
        status: StatusColors,
        parla: ParlaOverrides,
    ) -> Self {
        let tokens = crate::parla_tokens::resolve(appearance, &colors, &status, &parla);
        Self {
            name,
            appearance,
            kind: ThemeKind::User,
            colors,
            status,
            tokens,
            parla,
            typography: Typography::default(),
            radii: Radii::default(),
            motion: ThemeMotion::default(),
            sizes: Sizes::default(),
            depth: Depth::default(),
        }
    }

    /// Built-in brand, built-in high contrast, or user.
    pub fn kind(&self) -> ThemeKind {
        self.kind
    }

    pub(crate) fn with_kind(mut self, kind: ThemeKind) -> Self {
        self.kind = kind;
        self
    }

    pub(crate) fn with_sizes(mut self, sizes: Sizes) -> Self {
        self.sizes = sizes;
        self
    }

    /// The layout sizes the theme sets.
    pub fn sizes(&self) -> &Sizes {
        &self.sizes
    }

    pub(crate) fn with_typography(mut self, typography: Typography) -> Self {
        self.typography = typography;
        self
    }

    /// The fonts, text sizes, weights and line heights the theme file sets.
    pub fn typography(&self) -> &Typography {
        &self.typography
    }

    pub(crate) fn with_radii(mut self, radii: Radii) -> Self {
        self.radii = radii;
        self
    }

    /// The radius keys the theme sets.
    pub fn radii(&self) -> &Radii {
        &self.radii
    }

    pub(crate) fn with_motion(mut self, motion: ThemeMotion) -> Self {
        self.motion = motion;
        self
    }

    /// The animation lengths and curves the theme file sets.
    pub fn motion(&self) -> &ThemeMotion {
        &self.motion
    }

    pub(crate) fn with_depth(mut self, depth: Depth) -> Self {
        self.depth = depth;
        self
    }

    /// The shadows and focus ring this theme sets.
    pub fn depth(&self) -> &Depth {
        &self.depth
    }

    /// Interface colours.
    pub fn colors(&self) -> &ThemeColors {
        &self.colors
    }

    /// Status colours.
    pub fn status(&self) -> &StatusColors {
        &self.status
    }

    pub(crate) fn parla_overrides(&self) -> ParlaOverrides {
        self.parla
    }

    pub(crate) fn tokens(&self) -> ParlaTokens {
        self.tokens
    }
}

/// No theme with this name is registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeNotFound(pub String);

impl std::fmt::Display for ThemeNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "theme not found: {}", self.0)
    }
}

impl std::error::Error for ThemeNotFound {}

/// All known themes by name. A theme inserted under an existing name replaces it.
#[derive(Default)]
pub struct ThemeRegistry {
    themes: RwLock<HashMap<String, Arc<Theme>>>,
    /// Built-ins a user theme of the same name replaced, so removing that
    /// theme can bring them back. At most one per built-in.
    shadowed: RwLock<HashMap<String, Arc<Theme>>>,
}

struct GlobalRegistry(Arc<ThemeRegistry>);

impl Global for GlobalRegistry {}

impl ThemeRegistry {
    /// The app-wide registry. Panics before [`crate::init`].
    pub fn global(cx: &App) -> Arc<Self> {
        cx.global::<GlobalRegistry>().0.clone()
    }

    pub(crate) fn set_global(cx: &mut App) {
        cx.set_global(GlobalRegistry(Arc::new(Self::default())));
    }

    /// Looks a theme up by name.
    pub fn get(&self, name: &str) -> Result<Arc<Theme>, ThemeNotFound> {
        self.themes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| ThemeNotFound(name.to_string()))
    }

    /// Every registered theme, light ones first, each group sorted by name
    /// (the Settings window lists them as cards).
    pub fn list(&self) -> Vec<Arc<Theme>> {
        let mut all: Vec<Arc<Theme>> = self
            .themes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        // Parla Light, Parla Dark, the high contrast pair, then user themes,
        // light before dark, by name.
        let rank = |t: &Theme| match t.kind {
            ThemeKind::Brand => 0,
            ThemeKind::HighContrast => 1,
            ThemeKind::User => 2,
        };
        all.sort_by(|a, b| {
            (rank(a), a.appearance == Appearance::Dark, a.name.as_ref()).cmp(&(
                rank(b),
                b.appearance == Appearance::Dark,
                b.name.as_ref(),
            ))
        });
        all
    }

    /// Adds `theme`, replacing a same-named one.
    pub fn insert(&self, theme: Theme) {
        let mut themes = self.themes.write().unwrap_or_else(|e| e.into_inner());
        self.insert_locked(&mut themes, theme);
    }

    fn insert_locked(&self, themes: &mut HashMap<String, Arc<Theme>>, theme: Theme) {
        let name = theme.name.to_string();
        let old = themes.insert(name.clone(), Arc::new(theme));
        if let Some(old) = old
            && old.kind != ThemeKind::User
        {
            self.shadowed
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(name, old);
        }
    }

    /// Replaces the whole user set with `user`: user themes no longer present
    /// are forgotten and a built-in a removed user theme had replaced is back.
    pub(crate) fn reload_user(&self, user: Vec<Theme>) {
        let mut themes = self.themes.write().unwrap_or_else(|e| e.into_inner());
        themes.retain(|_, t| t.kind != ThemeKind::User);
        let mut shadowed = self.shadowed.write().unwrap_or_else(|e| e.into_inner());
        for (name, builtin) in shadowed.drain() {
            themes.insert(name, builtin);
        }
        drop(shadowed);
        for theme in user {
            self.insert_locked(&mut themes, theme);
        }
    }
}

struct GlobalTheme(Arc<Theme>);

impl Global for GlobalTheme {}

/// Makes `theme` the active one.
pub(crate) fn set_active(cx: &mut App, theme: Arc<Theme>) {
    cx.set_global(GlobalTheme(theme));
}

/// Runs `f` each time the active theme is replaced (a theme or appearance
/// change, an accent preset), for the life of the app. Event-driven: the
/// global's own change notification, no polling.
pub fn observe_theme(cx: &mut App, f: impl FnMut(&mut App) + 'static) {
    watch_theme(cx, f).detach();
}

/// [`observe_theme`] for an observer with a shorter life than the app: it stops
/// when the returned subscription is dropped.
pub fn watch_theme(cx: &mut App, mut f: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<GlobalTheme>(move |cx| f(cx))
}

/// Whether [`crate::init`] has activated a theme yet.
pub(crate) fn has_active(cx: &App) -> bool {
    cx.try_global::<GlobalTheme>().is_some()
}

/// Access to the active theme from an [`App`] (and anything that derefs to it).
pub trait ActiveTheme {
    /// The active theme. Panics before [`crate::init`].
    fn theme(&self) -> &Arc<Theme>;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Arc<Theme> {
        &self.global::<GlobalTheme>().0
    }
}
