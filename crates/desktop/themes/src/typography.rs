//! Fonts, text sizes, weights and line heights a theme file can set.
//!
//! The keys are flat and dotted, in the theme's `style` next to the colours:
//! `font.family.ui|mono` (string), `font.size.<step>` (number, px),
//! `font.weight.regular|medium|semibold|bold` (number) and
//! `line-height.body|message|code|display|heading|tight` (number, a multiple of
//! the font size). A value of the wrong type or out of range is dropped, like
//! an unparsable colour.
//!
//! The order is always the user's setting, then the theme, then the default.
//! Sizes, weights and line heights of the applied theme live in process-wide
//! atomics, read by [`crate::metrics`] without a context or an allocation;
//! font families need the context and go through [`fonts`].

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use gpui::{App, Global, SharedString};
use serde_json::{Map, Value};
use settings::{Settings, SettingsStore};

use crate::model::{ActiveTheme as _, Theme};

/// The default interface font.
pub const DEFAULT_UI_FAMILY: &str = "Inter";
/// The default code font.
pub const DEFAULT_MONO_FAMILY: &str = "JetBrains Mono";
/// The default interface text size in pixels (`font.size.md`).
pub const DEFAULT_UI_SIZE: f32 = 14.0;

const UI_FAMILY_KEY: &str = "font.family.ui";
const MONO_FAMILY_KEY: &str = "font.family.mono";

/// The text size steps, in the order of [`SIZE_STEPS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSize {
    Xs3,
    Xs2,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xl2,
    Xl3,
    Xl4,
    Xl5,
    Xl6,
    Title,
    Wordmark,
    Display,
    /// Supporting text: code blocks in messages, details and notes.
    Detail,
    /// Headings inside a message.
    Heading,
}

/// The font weights, in the order of [`WEIGHT_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

/// The line heights, in the order of [`LINE_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineHeight {
    Body,
    Message,
    Code,
    Display,
    Heading,
    Tight,
}

const SIZES: usize = 17;
const WEIGHTS: usize = 4;
const LINES: usize = 6;

/// The key and default in pixels of each size step, in [`FontSize`] order.
/// [`size_range`] derives what a theme may set from it.
const SIZE_STEPS: [(&str, f32); SIZES] = [
    ("font.size.3xs", 10.0),
    ("font.size.2xs", 11.0),
    ("font.size.xs", 12.0),
    ("font.size.sm", 13.0),
    ("font.size.md", DEFAULT_UI_SIZE),
    ("font.size.lg", 15.0),
    ("font.size.xl", 17.0),
    ("font.size.2xl", 20.0),
    ("font.size.3xl", 24.0),
    ("font.size.4xl", 32.0),
    ("font.size.5xl", 44.0),
    ("font.size.6xl", 72.0),
    ("font.size.title", 28.0),
    ("font.size.wordmark", 30.0),
    ("font.size.display", 40.0),
    ("font.size.detail", 14.0),
    ("font.size.heading", 18.0),
];
const WEIGHT_KEYS: [&str; WEIGHTS] = [
    "font.weight.regular",
    "font.weight.medium",
    "font.weight.semibold",
    "font.weight.bold",
];
const LINE_KEYS: [&str; LINES] = [
    "line-height.body",
    "line-height.message",
    "line-height.code",
    "line-height.display",
    "line-height.heading",
    "line-height.tight",
];

const WEIGHT_RANGE: (f32, f32) = (100.0, 900.0);
const LINE_RANGE: (f32, f32) = (0.8, 3.0);
const MAX_FAMILY_LEN: usize = 128;

/// What one theme sets; `None` keeps the default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typography {
    pub family_ui: Option<SharedString>,
    pub family_mono: Option<SharedString>,
    size: [Option<f32>; SIZES],
    weight: [Option<f32>; WEIGHTS],
    line_height: [Option<f32>; LINES],
}

impl Typography {
    /// The typography keys of a theme's `style`.
    pub(crate) fn parse(style: &Map<String, Value>) -> Self {
        let family = |key: &str| {
            let name = style.get(key)?.as_str()?.trim();
            (!name.is_empty() && name.len() <= MAX_FAMILY_LEN)
                .then(|| SharedString::from(name.to_string()))
        };
        let number = |key: &str, (min, max): (f32, f32)| {
            let v = style.get(key)?.as_f64()? as f32;
            (min..=max).contains(&v).then_some(v)
        };
        Self {
            family_ui: family(UI_FAMILY_KEY),
            family_mono: family(MONO_FAMILY_KEY),
            size: std::array::from_fn(|i| {
                let (key, default) = SIZE_STEPS[i];
                number(key, size_range(i, default))
            }),
            weight: WEIGHT_KEYS.map(|k| number(k, WEIGHT_RANGE)),
            line_height: LINE_KEYS.map(|k| number(k, LINE_RANGE)),
        }
    }

    /// The set keys with their value as JSON text, in a fixed order.
    pub(crate) fn entries(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for (key, family) in [
            (UI_FAMILY_KEY, &self.family_ui),
            (MONO_FAMILY_KEY, &self.family_mono),
        ] {
            if let Some(name) = family {
                out.push((key, Value::from(name.as_ref()).to_string()));
            }
        }
        let numbers = SIZE_STEPS
            .iter()
            .map(|(key, _)| key)
            .zip(&self.size)
            .chain(WEIGHT_KEYS.iter().zip(&self.weight))
            .chain(LINE_KEYS.iter().zip(&self.line_height));
        out.extend(numbers.filter_map(|(k, v)| v.map(|v| (*k, v.to_string()))));
        out
    }
}

/// What a theme may set step `i` to: the interface size has the range of the
/// user's Text size, every other 0.75 to 1.5 times its default in whole pixels.
/// Narrow on purpose: a range can grow without breaking a theme.
fn size_range(i: usize, default: f32) -> (f32, f32) {
    if i == FontSize::Md as usize {
        settings::UI_FONT_SIZE_RANGE
    } else {
        ((default * 0.75).round(), (default * 1.5).round())
    }
}

/// No value: the bits of a NaN that no parsed number has.
const UNSET: u32 = u32::MAX;

static SIZE: [AtomicU32; SIZES] = [const { AtomicU32::new(UNSET) }; SIZES];
static WEIGHT: [AtomicU32; WEIGHTS] = [const { AtomicU32::new(UNSET) }; WEIGHTS];
static LINE: [AtomicU32; LINES] = [const { AtomicU32::new(UNSET) }; LINES];
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn load(slot: &AtomicU32) -> Option<f32> {
    let bits = slot.load(Relaxed);
    (bits != UNSET).then(|| f32::from_bits(bits))
}

fn store(slot: &AtomicU32, v: Option<f32>) {
    slot.store(v.map_or(UNSET, f32::to_bits), Relaxed);
}

/// The design's size of `step`, in px.
pub(crate) fn default_size(step: FontSize) -> f32 {
    SIZE_STEPS[step as usize].1
}

/// The applied theme's size for `step`, if it sets one.
pub(crate) fn size(step: FontSize) -> Option<f32> {
    load(&SIZE[step as usize])
}

pub(crate) fn weight(step: Weight) -> Option<f32> {
    load(&WEIGHT[step as usize])
}

pub(crate) fn line_height(step: LineHeight) -> Option<f32> {
    load(&LINE[step as usize])
}

/// Makes `t` the applied typography. With the user's own `ui_font_size` set,
/// the theme's `font.size.md` is left out: that setting is this size.
pub(crate) fn install(t: &Typography, user_ui_size: bool) {
    for (i, (slot, v)) in SIZE.iter().zip(t.size).enumerate() {
        store(
            slot,
            v.filter(|_| !(user_ui_size && i == FontSize::Md as usize)),
        );
    }
    for (slot, v) in WEIGHT.iter().zip(t.weight) {
        store(slot, v);
    }
    for (slot, v) in LINE.iter().zip(t.line_height) {
        store(slot, v);
    }
}

/// What the last apply installed.
#[derive(Default)]
struct Applied {
    typography: Typography,
    explicit: ExplicitFonts,
}

impl Global for Applied {}

/// Records an apply; true when it changes what a view would draw: the theme's
/// typography moved, or the user took over or gave back a font it sets.
pub(crate) fn record(cx: &mut App, typography: &Typography, explicit: ExplicitFonts) -> bool {
    let last = cx.default_global::<Applied>();
    let changed = last.typography != *typography
        || (last.explicit != explicit && *typography != Typography::default());
    if changed || last.explicit != explicit {
        last.typography = typography.clone();
        last.explicit = explicit;
    }
    changed
}

pub(crate) fn bump_generation() {
    GENERATION.fetch_add(1, Relaxed);
}

/// Moves each time an applied theme changes the typography, so a view that
/// keeps measured rows knows to lay them out again.
pub fn generation() -> u64 {
    GENERATION.load(Relaxed)
}

/// Which font settings the user's `settings.json` sets. A set one wins over
/// the theme, even when it equals the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExplicitFonts {
    pub ui_family: bool,
    pub mono_family: bool,
    pub ui_size: bool,
}

impl Global for ExplicitFonts {}

/// Records which font settings the user set. The next [`crate::apply`]
/// follows it.
pub fn set_explicit_fonts(cx: &mut App, explicit: ExplicitFonts) {
    cx.set_global(explicit);
}

/// The last value given to [`set_explicit_fonts`] (none set when never given).
pub fn explicit_fonts(cx: &App) -> ExplicitFonts {
    cx.try_global::<ExplicitFonts>()
        .copied()
        .unwrap_or_default()
}

/// The interface and code font to draw with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fonts<'a> {
    pub ui: &'a str,
    pub mono: &'a str,
    /// The interface text size in pixels.
    pub size: f32,
}

/// The one place that orders the user's setting, `theme` and the default.
/// Without a user's own key, `settings` holds the default.
pub fn resolve_fonts<'a>(
    theme: Option<&'a Theme>,
    settings: Option<&'a Settings>,
    explicit: ExplicitFonts,
) -> Fonts<'a> {
    let t = theme.map(Theme::typography);
    let family = |user: bool, set: Option<&'a str>, themed: Option<&'a str>, default| match set {
        Some(set) if user => set,
        _ => themed.or(set).unwrap_or(default),
    };
    let themed_size = t.and_then(|t| t.size[FontSize::Md as usize]);
    let size = match settings {
        Some(s) if explicit.ui_size => s.ui_font_size,
        _ => themed_size
            .or(settings.map(|s| s.ui_font_size))
            .unwrap_or(DEFAULT_UI_SIZE),
    };
    Fonts {
        ui: family(
            explicit.ui_family,
            settings.map(|s| s.ui_font_family.as_str()),
            t.and_then(|t| t.family_ui.as_deref()),
            DEFAULT_UI_FAMILY,
        ),
        mono: family(
            explicit.mono_family,
            settings.map(|s| s.buffer_font_family.as_str()),
            t.and_then(|t| t.family_mono.as_deref()),
            DEFAULT_MONO_FAMILY,
        ),
        size,
    }
}

/// [`resolve_fonts`] for the active theme and the settings in force, with each
/// family spelled as it loads, or replaced by the bundled one of its kind.
pub fn fonts(cx: &App) -> Fonts<'_> {
    let theme = crate::model::has_active(cx).then(|| &**cx.theme());
    let settings = cx.try_global::<SettingsStore>().map(SettingsStore::current);
    let mut fonts = resolve_fonts(theme, settings, explicit_fonts(cx));
    substitute(cx, &mut fonts);
    fonts
}

/// A name no font has, so GPUI resolves it to its fallback font.
const PROBE_FAMILY: &str = "parla-no-such-font";

/// The named families that do not load as written, as of the last apply, each
/// with the spelling that does, or `None` for the bundled face.
#[derive(Default)]
struct Substitutes(Vec<(String, Option<SharedString>)>);

impl Global for Substitutes {}

/// Whether the text system loads `family` itself rather than a fallback.
/// `listed` is every family name it reports.
fn loads(cx: &App, listed: &[String], family: &str) -> bool {
    // The web text system stands another font in for one it lacks, so only its
    // list can tell. It loads only the fonts it was given, and lists them all.
    if cfg!(target_family = "wasm") {
        return listed.iter().any(|name| name == family);
    }
    let text = cx.text_system();
    let id = text.resolve_font(&gpui::font(SharedString::from(family.to_string())));
    // Another name may share the id, so compare with the fallback too. The
    // probe only runs once a fallback is known to exist: without one GPUI panics.
    text.get_font_for_id(id)
        .is_some_and(|font| font.family.as_ref() == family)
        || id != text.resolve_font(&gpui::font(PROBE_FAMILY))
}

/// Looks up which of the named families load; true when the answer changed.
/// Bundled families are not looked up: [`substitute`] knows their spelling.
pub(crate) fn record_substitutes(
    cx: &mut App,
    typography: &Typography,
    settings: &Settings,
) -> bool {
    let named = [
        Some(settings.ui_font_family.as_str()),
        Some(settings.buffer_font_family.as_str()),
        typography.family_ui.as_deref(),
        typography.family_mono.as_deref(),
    ]
    .into_iter()
    .flatten()
    // A leading dot is GPUI's alias for a system font.
    .filter(|f| bundled(f).is_none() && !f.starts_with('.'));
    let mut listed = None;
    let mut substitutes = Vec::new();
    for family in named {
        let listed = listed.get_or_insert_with(|| cx.text_system().all_font_names());
        // A text system that lists nothing cannot say what is missing.
        if listed.is_empty() || loads(cx, listed, family) {
            continue;
        }
        let spelling = listed
            .iter()
            .find(|name| name.eq_ignore_ascii_case(family) && loads(cx, listed, name))
            .map(|name| SharedString::from(name.clone()));
        substitutes.push((family.to_string(), spelling));
    }
    let last = cx.default_global::<Substitutes>();
    let changed = last.0 != substitutes;
    last.0 = substitutes;
    changed
}

/// The bundled family `name` spells, in any case.
fn bundled(name: &str) -> Option<&'static str> {
    [DEFAULT_UI_FAMILY, DEFAULT_MONO_FAMILY]
        .into_iter()
        .find(|family| family.eq_ignore_ascii_case(name))
}

/// Spells each family as it loads, with the bundled face of the same kind in
/// place of one that does not.
pub(crate) fn substitute<'a>(cx: &'a App, fonts: &mut Fonts<'a>) {
    let substitutes = cx.try_global::<Substitutes>();
    fonts.ui = drawable(substitutes, fonts.ui, DEFAULT_UI_FAMILY);
    fonts.mono = drawable(substitutes, fonts.mono, DEFAULT_MONO_FAMILY);
}

fn drawable<'a>(
    substitutes: Option<&'a Substitutes>,
    name: &'a str,
    default: &'static str,
) -> &'a str {
    if let Some(family) = bundled(name) {
        return family;
    }
    match substitutes.and_then(|s| s.0.iter().find(|(asked, _)| asked == name)) {
        Some((_, spelling)) => spelling.as_deref().unwrap_or(default),
        None => name,
    }
}
