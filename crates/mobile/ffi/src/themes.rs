//! Imported theme files: stored under the data directory's `themes/`, picked
//! per appearance as on the desktop (`/theme/light`, `/theme/dark`), and read
//! out as colour overrides of the apps' generated tokens.
//!
//! A theme file is untrusted input: its size and theme count are capped, and a
//! file that fails any check is not stored.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use settings::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME};
use theme_file::{Appearance, Family, RawTheme};

use crate::{ParlaCore, ParlaError};

/// The largest theme file read.
const MAX_BYTES: usize = 256 * 1024;
/// The most themes one file may hold.
const MAX_THEMES: usize = 32;
/// The longest theme name, in characters.
const MAX_NAME: usize = 100;
/// Names of the built-in themes, which a file may not take.
const BUILT_IN: [&str; 4] = [
    DEFAULT_LIGHT_THEME,
    DEFAULT_DARK_THEME,
    "Parla High Contrast Light",
    "Parla High Contrast Dark",
];

/// One theme a slot offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoice {
    pub name: String,
    pub label: String,
    pub selected: bool,
    pub removable: bool,
}

/// The themes of the light and the dark slot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoices {
    pub light: Vec<ThemeChoice>,
    pub dark: Vec<ThemeChoice>,
}

/// What became of an import.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ThemeImport {
    Imported { names: Vec<String> },
    Rejected { message: String },
}

/// A stored file that still reads as a theme file.
struct Stored {
    path: PathBuf,
    family: Family,
}

/// Checks `bytes`, giving the themes or the id of the message refusing them.
fn validate(bytes: &[u8]) -> Result<Family, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err("mobile-theme-error-too-large");
    }
    let mut family = theme_file::parse_family(bytes).map_err(|_| "mobile-theme-error-invalid")?;
    if family.themes.is_empty() {
        return Err("mobile-theme-error-empty");
    }
    if family.themes.len() > MAX_THEMES {
        return Err("mobile-theme-error-invalid");
    }
    for theme in &mut family.themes {
        theme.name = theme.name.trim().to_string();
        if theme.name.is_empty()
            || theme.name.chars().count() > MAX_NAME
            || theme.name.chars().any(hidden)
        {
            return Err("mobile-theme-error-name");
        }
        if BUILT_IN.contains(&theme.name.as_str()) {
            return Err("mobile-theme-error-built-in");
        }
    }
    Ok(family)
}

/// Characters that do not show in a name or reorder the text around it.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

impl ParlaCore {
    fn stored_themes(&self) -> Vec<Stored> {
        let Ok(entries) = std::fs::read_dir(&self.paths.themes_dir) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.retain(|p| p.extension().is_some_and(|e| e == "json"));
        paths.sort();
        paths
            .into_iter()
            .filter_map(|path| {
                let size = path.metadata().ok()?.len();
                if size > MAX_BYTES as u64 {
                    return None;
                }
                let family = validate(&std::fs::read(&path).ok()?).ok()?;
                Some(Stored { path, family })
            })
            .collect()
    }

    fn selected_theme(&self, appearance: Appearance) -> String {
        let settings = self.settings();
        let theme = &settings.current().theme;
        match appearance {
            Appearance::Light => theme.light.clone(),
            Appearance::Dark => theme.dark.clone(),
        }
    }

    fn picked(&self, appearance: Appearance) -> Option<RawTheme> {
        let name = self.selected_theme(appearance);
        self.stored_themes()
            .into_iter()
            .flat_map(|s| s.family.themes)
            .find(|t| t.appearance == appearance && t.name == name)
    }

    fn slot(&self, stored: &[Stored], appearance: Appearance) -> Vec<ThemeChoice> {
        let default = default_name(appearance);
        let mut names: Vec<&str> = stored
            .iter()
            .flat_map(|s| &s.family.themes)
            .filter(|t| t.appearance == appearance)
            .map(|t| t.name.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        let wanted = self.selected_theme(appearance);
        let selected = if names.contains(&wanted.as_str()) {
            wanted.as_str()
        } else {
            default
        };
        let default_label = self.localize("mobile-theme-default".into(), HashMap::new());
        std::iter::once((default, default_label, false))
            .chain(names.iter().map(|n| (*n, (*n).to_string(), true)))
            .map(|(name, label, removable)| ThemeChoice {
                name: name.to_string(),
                label,
                selected: name == selected,
                removable,
            })
            .collect()
    }

    fn rejected(&self, id: &str) -> ThemeImport {
        ThemeImport::Rejected {
            message: self.localize(id.into(), HashMap::new()),
        }
    }

    fn write_theme(&self, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.paths.themes_dir)?;
        let name = format!("theme-{}.json", uuid::Uuid::new_v4());
        replace_file(&self.paths.themes_dir.join(name), bytes)
    }
}

/// Writes `path` whole or not at all.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, path)
}

/// Takes `name` of `appearance` out of the file at `path`, deleting it with its
/// last theme. A failure leaves the file as it was.
fn remove_from_file(path: &Path, name: &str, appearance: Appearance) -> std::io::Result<()> {
    let bytes = std::fs::read(path)?;
    match theme_file::without_theme(&bytes, name, appearance).map_err(std::io::Error::other)? {
        None => std::fs::remove_file(path),
        // Rewriting can grow the text: never store what would not read back.
        Some(rest) if validate(&rest).is_ok() => replace_file(path, &rest),
        Some(_) => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

fn default_name(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Light => DEFAULT_LIGHT_THEME,
        Appearance::Dark => DEFAULT_DARK_THEME,
    }
}

fn appearance_of(dark: bool) -> Appearance {
    if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

fn pointer_of(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Light => "/theme/light",
        Appearance::Dark => "/theme/dark",
    }
}

#[uniffi::export]
impl ParlaCore {
    /// The themes of each slot, the picked one marked.
    pub fn theme_choices(&self) -> ThemeChoices {
        let stored = self.stored_themes();
        ThemeChoices {
            light: self.slot(&stored, Appearance::Light),
            dark: self.slot(&stored, Appearance::Dark),
        }
    }

    /// Stores the themes of a theme file. A stored file sharing a theme name
    /// with it is replaced. Picks nothing; a refused file changes nothing.
    pub fn import_theme(&self, bytes: Vec<u8>) -> ThemeImport {
        let family = match validate(&bytes) {
            Ok(family) => family,
            Err(id) => return self.rejected(id),
        };
        let names: Vec<String> = family.themes.into_iter().map(|t| t.name).collect();
        let before = self.stored_themes();
        if self.write_theme(&bytes).is_err() {
            return self.rejected("mobile-theme-error-save");
        }
        for old in before {
            if old.family.themes.iter().any(|t| names.contains(&t.name))
                && let Err(e) = std::fs::remove_file(&old.path)
            {
                log::warn!("could not remove a replaced theme file: {e}");
            }
        }
        ThemeImport::Imported { names }
    }

    /// Picks `name` for the dark or the light slot.
    pub fn select_theme(&self, dark: bool, name: String) -> Result<(), ParlaError> {
        let appearance = appearance_of(dark);
        let offered = self.slot(&self.stored_themes(), appearance);
        if !offered.iter().any(|c| c.name == name) {
            return Err(ParlaError::InvalidInput {
                detail: format!("no theme {name:?} for this appearance"),
            });
        }
        let value = serde_json::Value::String(name).to_string();
        self.set_setting(pointer_of(appearance).into(), value)
    }

    /// Removes `name` from the dark or the light slot. The other themes of its
    /// file stay; a slot that had picked it goes back to Parla's.
    pub fn remove_theme(&self, dark: bool, name: String) -> Result<(), ParlaError> {
        let appearance = appearance_of(dark);
        let held: Vec<Stored> = (self.stored_themes().into_iter())
            .filter(|s| {
                (s.family.themes.iter()).any(|t| t.appearance == appearance && t.name == name)
            })
            .collect();
        if held.is_empty() {
            return Err(ParlaError::InvalidInput {
                detail: format!("no imported theme {name:?}"),
            });
        }
        let picked = self.selected_theme(appearance) == name;
        for stored in &held {
            remove_from_file(&stored.path, &name, appearance).map_err(|e| ParlaError::Io {
                detail: e.to_string(),
            })?;
        }
        if picked {
            let value = serde_json::Value::from(default_name(appearance)).to_string();
            self.set_setting(pointer_of(appearance).into(), value)?;
        }
        Ok(())
    }

    /// The colours of the picked theme, by token name, as 0xAARRGGBB. Only the
    /// tokens the file sets or derives from; the rest stay the generated ones.
    pub fn theme_colors(&self, dark: bool) -> HashMap<String, u32> {
        let Some(theme) = self.picked(appearance_of(dark)) else {
            return HashMap::new();
        };
        colors(&theme)
            .into_iter()
            .map(|(token, rgba)| (token.to_string(), rgba.rotate_right(8)))
            .collect()
    }
}

/// Where a token's colour comes from.
#[derive(Clone, Copy)]
enum Source {
    /// A key of `style`.
    Key(&'static str),
    /// A key of `style.parla`.
    Parla(&'static str),
    /// `style.syntax.<class>.color`.
    Syntax(&'static str),
    /// A token resolved earlier in the table.
    Token(&'static str),
    /// Another source with its alpha multiplied.
    Faded(&'static Source, f32),
}

use Source::{Faded, Key, Parla, Syntax, Token};

/// The mobile colour tokens and the theme keys behind each, the first one the
/// file sets winning. The same chain as the desktop (`themes`).
const TOKENS: &[(&str, &[Source])] = &[
    ("bgApp", &[Key("background")]),
    ("bgSurface", &[Key("surface.background")]),
    ("bgRaised", &[Key("elevated_surface.background")]),
    ("bgSunken", &[Parla("bg_sunken"), Key("background")]),
    ("bgHover", &[Key("element.hover")]),
    ("bgActive", &[Key("element.active")]),
    ("bgSelected", &[Key("element.selected")]),
    ("bgOverlay", &[Parla("bg_overlay")]),
    (
        "bgBroadcast",
        &[Parla("bg_broadcast"), Faded(&Key("text.accent"), 0.06)],
    ),
    ("bgSkeleton", &[Parla("bg_skeleton"), Key("border.strong")]),
    ("borderDefault", &[Key("border")]),
    ("borderSubtle", &[Parla("border_subtle"), Key("border")]),
    ("borderStrong", &[Key("border.strong")]),
    (
        "borderControl",
        &[Parla("border_control"), Key("border.strong")],
    ),
    ("borderFocus", &[Key("border.focused")]),
    ("textDefault", &[Key("text")]),
    ("textMuted", &[Key("text.muted")]),
    ("textSubtle", &[Parla("text_subtle"), Key("text.muted")]),
    ("textLink", &[Key("text.accent")]),
    ("textOnAccent", &[Key("text.on_accent")]),
    ("textInverse", &[Key("background")]),
    ("accentDefault", &[Key("element.background")]),
    ("accentHover", &[Key("element.background")]),
    ("accentText", &[Token("textOnAccent")]),
    ("accentSoft", &[Key("accent.soft")]),
    ("accentSoftText", &[Parla("accent_soft_text"), Key("text")]),
    ("signalDefault", &[Parla("signal"), Key("text.accent")]),
    (
        "signalSoft",
        &[Parla("signal_soft"), Faded(&Key("text.accent"), 0.14)],
    ),
    ("signalText", &[Parla("signal_text"), Key("text.accent")]),
    ("viewerBg", &[Parla("viewer_bg"), Key("background")]),
    ("viewerStage", &[Parla("viewer_stage"), Key("background")]),
    ("viewerText", &[Parla("viewer_text"), Key("text")]),
    ("viewerMuted", &[Parla("viewer_muted"), Key("text.muted")]),
    ("viewerBorder", &[Parla("viewer_border"), Key("border")]),
    (
        "viewerControlHover",
        &[Parla("viewer_control_hover"), Key("element.hover")],
    ),
    (
        "viewerNavBg",
        &[Parla("viewer_nav_bg"), Key("elevated_surface.background")],
    ),
    (
        "viewerFocus",
        &[Parla("viewer_focus"), Key("border.focused")],
    ),
    (
        "viewerPaperSelection",
        &[Parla("viewer_paper_selection"), Key("element.selected")],
    ),
    (
        "viewerPaperFocus",
        &[Parla("viewer_paper_focus"), Key("border.focused")],
    ),
    (
        "sidebarBg",
        &[Parla("sidebar_background"), Key("panel.background")],
    ),
    ("sidebarText", &[Parla("sidebar_text"), Key("text")]),
    (
        "sidebarTextStrong",
        &[Parla("sidebar_text_strong"), Token("sidebarText")],
    ),
    (
        "sidebarMuted",
        &[Parla("sidebar_muted"), Faded(&Token("sidebarText"), 0.65)],
    ),
    (
        "sidebarHover",
        &[Parla("sidebar_hover"), Faded(&Token("sidebarText"), 0.07)],
    ),
    (
        "sidebarActive",
        &[Parla("sidebar_active"), Key("element.selected")],
    ),
    (
        "sidebarBorder",
        &[Parla("sidebar_border"), Faded(&Token("sidebarText"), 0.1)],
    ),
    ("sidebarRail", &[Parla("sidebar_rail"), Token("sidebarBg")]),
    (
        "mentionBg",
        &[
            Parla("mention_background"),
            Faded(&Key("text.accent"), 0.14),
        ],
    ),
    ("mentionText", &[Parla("mention_text"), Key("text")]),
    (
        "mentionRow",
        &[
            Parla("message_mention_background"),
            Key("editor.document_highlight.read_background"),
        ],
    ),
    ("badgeBg", &[Key("error")]),
    ("badgeText", &[Parla("danger_text")]),
    (
        "presenceActive",
        &[Parla("presence_active"), Key("success")],
    ),
    ("presenceAway", &[Parla("presence_away"), Key("warning")]),
    ("presenceDnd", &[Key("error")]),
    ("statusSuccess", &[Key("success")]),
    (
        "statusSuccessSoft",
        &[Parla("success_soft"), Faded(&Key("success"), 0.14)],
    ),
    ("statusWarning", &[Key("warning")]),
    (
        "statusWarningSoft",
        &[Parla("warning_soft"), Faded(&Key("warning"), 0.14)],
    ),
    ("statusDanger", &[Key("error")]),
    (
        "statusDangerSoft",
        &[Parla("danger_soft"), Faded(&Key("error"), 0.14)],
    ),
    ("statusInfo", &[Parla("info"), Key("info")]),
    (
        "statusInfoSoft",
        &[Parla("info_soft"), Key("info.background")],
    ),
    ("statusDangerText", &[Parla("danger_text")]),
    ("statusWarningText", &[Parla("warning_text")]),
    ("avatarText", &[Parla("avatar_text")]),
    ("switchThumb", &[Parla("switch_thumb")]),
    ("scrollbarThumb", &[Key("scrollbar.thumb.background")]),
    (
        "scrollbarThumbHover",
        &[Key("scrollbar.thumb.hover_background")],
    ),
    (
        "selectionBackground",
        &[
            Parla("selection_background"),
            Faded(&Key("text.accent"), 0.3),
        ],
    ),
    ("chart1", &[Parla("chart_1")]),
    ("chart2", &[Parla("chart_2")]),
    ("chart3", &[Parla("chart_3")]),
    ("chart4", &[Parla("chart_4")]),
    ("chart5", &[Parla("chart_5")]),
    ("chart6", &[Parla("chart_6")]),
    ("chart7", &[Parla("chart_7")]),
    ("chart8", &[Parla("chart_8")]),
    ("codeBg", &[Key("editor.background")]),
    ("codeText", &[Parla("code_text"), Key("text.accent")]),
    ("codeBorder", &[Parla("code_border"), Key("border")]),
    ("codeKeyword", &[Syntax("keyword"), Key("text.accent")]),
    ("codeString", &[Syntax("string"), Key("success")]),
    ("codeFunction", &[Syntax("function"), Key("text")]),
    ("codeComment", &[Syntax("comment"), Key("text.muted")]),
    ("codeNumber", &[Syntax("number"), Key("warning")]),
    ("codeType", &[Syntax("type"), Key("error")]),
];

/// The tokens `theme` colours, as 0xRRGGBBAA. Keys of other kinds and colours
/// that do not parse are ignored.
fn colors(theme: &RawTheme) -> BTreeMap<&'static str, u32> {
    let mut out = BTreeMap::new();
    for (token, sources) in TOKENS {
        if let Some(rgba) = sources.iter().find_map(|s| resolve(theme, &out, *s)) {
            out.insert(*token, rgba);
        }
        if *token == "textOnAccent"
            && !out.contains_key(token)
            && let Some(rgba) = readable_on_accent(theme)
        {
            out.insert(*token, rgba);
        }
    }
    out
}

fn resolve(theme: &RawTheme, done: &BTreeMap<&'static str, u32>, from: Source) -> Option<u32> {
    let value = match from {
        Key(key) => theme.style.get(key),
        Parla(key) => theme.style.get("parla")?.get(key),
        Syntax(class) => theme.style.get("syntax")?.get(class)?.get("color"),
        Token(token) => return done.get(token).copied(),
        Faded(from, factor) => {
            let rgba = resolve(theme, done, *from)?;
            let alpha = ((rgba & 0xff) as f32 * factor).round() as u32;
            return Some((rgba & 0xffff_ff00) | alpha);
        }
    };
    theme_file::parse_color(value?.as_str()?)
}

/// A file that fills controls without saying which text goes on them gets
/// whichever of its text and background reads better there, as the desktop
/// does (the fallbacks are the desktop's for a key the file leaves out).
fn readable_on_accent(theme: &RawTheme) -> Option<u32> {
    let get = |key| resolve(theme, &BTreeMap::new(), Key(key));
    let fill = get("element.background")?;
    let (text, background) = match theme.appearance {
        Appearance::Light => (0x2723_1dff, 0xf7f4_ecff),
        Appearance::Dark => (0xece6_dbff, 0x1d1a_17ff),
    };
    let text = get("text").unwrap_or(text);
    let background = get("background").unwrap_or(background);
    Some(if contrast(fill, text) >= contrast(fill, background) {
        text
    } else {
        background
    })
}

/// WCAG contrast ratio of two 0xRRGGBBAA colours, alpha ignored.
fn contrast(a: u32, b: u32) -> f32 {
    let luminance = |c: u32| {
        let channel = |shift: u32| {
            let v = ((c >> shift) & 0xff) as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(24) + 0.7152 * channel(16) + 0.0722 * channel(8)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
