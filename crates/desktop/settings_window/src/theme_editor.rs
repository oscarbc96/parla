//! The theme editor (the ThemeEditor board), a sub-page of Appearance: the
//! active theme's colour tokens in groups, each with a hex field and its
//! contrast against the group's ground, a live preview and the JSON that Save
//! writes to the themes folder. The draft model here is pure; the page is in
//! `theme_editor_page.rs`.

use std::io;
use std::path::{Path, PathBuf};

use gpui::Hsla;
use themes::Theme;

/// What a token's contrast is checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Against {
    /// The group's base token (the token itself shows "Base").
    Base,
    /// Another token: text on a fill is checked against that fill.
    Key(&'static str),
    /// Not checked (a soft wash, a rail).
    None,
}

/// One editable colour.
#[derive(Clone, Copy, Debug)]
pub struct TokenDef {
    /// The theme file key, as [`themes::color_entries`] names it.
    pub key: &'static str,
    /// The catalog id of its human name.
    pub label: &'static str,
    pub against: Against,
    /// The ratio that passes: 4.5 for text, 3 for marks and fills (WCAG AA).
    pub min: f32,
}

/// A group of tokens in the editor's first column.
#[derive(Clone, Copy, Debug)]
pub struct GroupDef {
    /// Stable id: control ids use it.
    pub id: &'static str,
    /// The catalog id of its name.
    pub label: &'static str,
    /// The ground the group's contrast is checked against.
    pub base: &'static str,
    /// The catalog id of the "Contrast is checked against ..." caption.
    pub caption: &'static str,
    /// The colours drawn beside the group's name.
    pub swatches: &'static [&'static str],
    pub tokens: &'static [TokenDef],
}

const TEXT: f32 = 4.5;
const MARK: f32 = 3.0;

const fn token(key: &'static str, label: &'static str, against: Against, min: f32) -> TokenDef {
    TokenDef {
        key,
        label,
        against,
        min,
    }
}

/// The groups, in the board's order.
pub static GROUPS: [GroupDef; 8] = [
    GroupDef {
        id: "surfaces",
        label: "theme-editor-group-surfaces",
        base: "text",
        caption: "theme-editor-against-text",
        swatches: &["background", "surface.background", "panel.background"],
        tokens: &[
            token(
                "background",
                "theme-editor-token-app-background",
                Against::Base,
                TEXT,
            ),
            token(
                "surface.background",
                "theme-editor-token-surface",
                Against::Base,
                TEXT,
            ),
            token(
                "elevated_surface.background",
                "theme-editor-token-raised",
                Against::Base,
                TEXT,
            ),
            token(
                "panel.background",
                "theme-editor-token-panel",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.bg_sunken",
                "theme-editor-token-sunken",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.scrollbar_thumb",
                "theme-editor-token-scrollbar",
                Against::None,
                MARK,
            ),
            token(
                "parla.scrollbar_thumb_hover",
                "theme-editor-token-scrollbar-hover",
                Against::None,
                MARK,
            ),
            token(
                "parla.scrollbar_track",
                "theme-editor-token-scrollbar-track",
                Against::None,
                MARK,
            ),
            token(
                "parla.marker",
                "theme-editor-token-marker",
                Against::None,
                MARK,
            ),
            token(
                "parla.titlebar_control_background",
                "theme-editor-token-titlebar-control",
                Against::None,
                MARK,
            ),
        ],
    },
    GroupDef {
        id: "text",
        label: "theme-editor-group-text",
        base: "background",
        caption: "theme-editor-against-background",
        swatches: &["text", "text.muted", "parla.text_subtle"],
        tokens: &[
            token("text", "theme-editor-token-text", Against::Base, TEXT),
            token(
                "text.muted",
                "theme-editor-token-muted",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.text_subtle",
                "theme-editor-token-subtle",
                Against::Base,
                TEXT,
            ),
            token(
                "text.accent",
                "theme-editor-token-link",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.code_text",
                "theme-editor-token-code",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.selection_background",
                "theme-editor-token-selection",
                Against::Key("text"),
                TEXT,
            ),
            token(
                "parla.link_hover",
                "theme-editor-token-link-hover",
                Against::Base,
                TEXT,
            ),
        ],
    },
    GroupDef {
        id: "accent",
        label: "theme-editor-group-accent",
        base: "background",
        caption: "theme-editor-against-background",
        swatches: &["element.background", "accent.soft", "parla.signal"],
        tokens: &[
            token(
                "element.background",
                "theme-editor-token-accent",
                Against::Base,
                MARK,
            ),
            token(
                "text.on_accent",
                "theme-editor-token-on-accent",
                Against::Key("element.background"),
                TEXT,
            ),
            token(
                "accent.soft",
                "theme-editor-token-soft-accent",
                Against::None,
                MARK,
            ),
            token(
                "parla.accent_soft_text",
                "theme-editor-token-on-soft-accent",
                Against::Key("accent.soft"),
                TEXT,
            ),
            token(
                "border.focused",
                "theme-editor-token-focus-ring",
                Against::Base,
                MARK,
            ),
            token(
                "parla.signal",
                "theme-editor-token-signal",
                Against::Base,
                MARK,
            ),
            token(
                "parla.on_accent_divider",
                "theme-editor-token-accent-divider",
                Against::None,
                MARK,
            ),
            token(
                "parla.clip_thumb_glow",
                "theme-editor-token-clip-glow",
                Against::None,
                MARK,
            ),
        ],
    },
    GroupDef {
        id: "sidebar",
        label: "theme-editor-group-sidebar",
        base: "parla.sidebar_background",
        caption: "theme-editor-against-sidebar",
        swatches: &[
            "parla.sidebar_background",
            "parla.sidebar_active",
            "parla.sidebar_text",
        ],
        tokens: &[
            token(
                "parla.sidebar_background",
                "theme-editor-token-background",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.sidebar_text",
                "theme-editor-token-text",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.sidebar_text_strong",
                "theme-editor-token-text-strong",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.sidebar_muted",
                "theme-editor-token-muted",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.sidebar_active",
                "theme-editor-token-active-row",
                Against::Key("parla.sidebar_text_strong"),
                TEXT,
            ),
            token(
                "parla.sidebar_rail",
                "theme-editor-token-rail",
                Against::None,
                MARK,
            ),
        ],
    },
    GroupDef {
        id: "mentions",
        label: "theme-editor-group-mentions",
        base: "parla.mention_background",
        caption: "theme-editor-against-mention",
        swatches: &[
            "parla.mention_background",
            "parla.mention_text",
            "parla.message_mention_background",
        ],
        tokens: &[
            token(
                "parla.mention_background",
                "theme-editor-token-chip",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.mention_text",
                "theme-editor-token-chip-text",
                Against::Base,
                TEXT,
            ),
            token(
                "parla.message_mention_background",
                "theme-editor-token-mentioned-row",
                Against::Key("text"),
                TEXT,
            ),
        ],
    },
    GroupDef {
        id: "presence",
        label: "theme-editor-group-presence",
        base: "parla.sidebar_background",
        caption: "theme-editor-against-sidebar",
        swatches: &["parla.presence_active", "parla.presence_away"],
        tokens: &[
            token(
                "parla.presence_active",
                "theme-editor-token-active",
                Against::Base,
                MARK,
            ),
            token(
                "parla.presence_away",
                "theme-editor-token-away",
                Against::Base,
                MARK,
            ),
        ],
    },
    GroupDef {
        id: "status",
        label: "theme-editor-group-status",
        base: "background",
        caption: "theme-editor-against-background",
        swatches: &["success", "warning", "error"],
        tokens: &[
            token("success", "theme-editor-token-success", Against::Base, TEXT),
            token("warning", "theme-editor-token-warning", Against::Base, TEXT),
            token("error", "theme-editor-token-danger", Against::Base, TEXT),
            token("info", "theme-editor-token-info", Against::Base, TEXT),
            token(
                "parla.success_hover",
                "theme-editor-token-success-hover",
                Against::Base,
                MARK,
            ),
            token(
                "parla.danger_hover",
                "theme-editor-token-danger-hover",
                Against::Base,
                MARK,
            ),
            token(
                "parla.danger_soft_hover",
                "theme-editor-token-danger-soft-hover",
                Against::None,
                MARK,
            ),
            token(
                "parla.call_ring_inner",
                "theme-editor-token-ring-inner",
                Against::None,
                MARK,
            ),
            token(
                "parla.call_ring_outer",
                "theme-editor-token-ring-outer",
                Against::None,
                MARK,
            ),
            token(
                "parla.call_mark_background",
                "theme-editor-token-call-mark",
                Against::None,
                MARK,
            ),
        ],
    },
    GroupDef {
        id: "logo",
        label: "theme-editor-group-logo",
        base: "parla.logo.background",
        caption: "theme-editor-against-logo",
        swatches: &[
            "parla.logo.bubble",
            "parla.logo.accent_1",
            "parla.logo.accent_2",
            "parla.logo.accent_3",
        ],
        tokens: &[
            token(
                "parla.logo.background",
                "theme-editor-token-background",
                Against::Base,
                MARK,
            ),
            token(
                "parla.logo.bubble",
                "theme-editor-token-bubble",
                Against::Base,
                MARK,
            ),
            token(
                "parla.logo.accent_1",
                "theme-editor-token-accent-1",
                Against::Base,
                MARK,
            ),
            token(
                "parla.logo.accent_2",
                "theme-editor-token-accent-2",
                Against::Base,
                MARK,
            ),
            token(
                "parla.logo.accent_3",
                "theme-editor-token-accent-3",
                Against::Base,
                MARK,
            ),
        ],
    },
];

/// The checked tokens drawn with alpha over the app background: their ratio is
/// that of the colour as seen.
const OVER_BACKGROUND: [&str; 4] = [
    "parla.selection_background",
    "parla.success_hover",
    "parla.danger_hover",
    "parla.link_hover",
];

/// A token's contrast pill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Contrast {
    /// The group's base token itself.
    Base,
    /// Meets its minimum ratio.
    Pass(f32),
    /// Below its minimum ratio.
    Fail(f32),
    /// Not checked.
    None,
}

/// A theme being edited: the theme it started from and the changed tokens.
#[derive(Clone, Debug)]
pub struct ThemeDraft {
    base: Theme,
    /// The name of the theme the first draft was forked from.
    forked_from: String,
    /// The name the saved theme gets.
    name: String,
    entries: Vec<(&'static str, Hsla)>,
    edits: Vec<(&'static str, Hsla)>,
    /// `entries` with the colours that follow an edited one.
    drafted: Vec<(&'static str, Hsla)>,
}

impl ThemeDraft {
    /// A draft of `base` that saves as `name`.
    pub fn new(base: Theme, name: String) -> Self {
        let forked_from = base.name.to_string();
        let entries = themes::color_entries(&base);
        Self {
            base,
            forked_from,
            name,
            drafted: entries.clone(),
            entries,
            edits: Vec::new(),
        }
    }

    /// Starts again from `theme` (the saved file), keeping the names.
    pub fn rebase(&mut self, theme: Theme) {
        self.entries = themes::color_entries(&theme);
        self.base = theme;
        self.edits.clear();
        self.drafted = self.entries.clone();
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn forked_from(&self) -> &str {
        &self.forked_from
    }

    pub fn base(&self) -> &Theme {
        &self.base
    }

    /// The file Save writes, inside the themes folder.
    pub fn file_name(&self) -> String {
        file_name(&self.name)
    }

    /// The value of `key` in the theme the draft started from.
    pub fn base_value(&self, key: &str) -> Hsla {
        self.entries
            .iter()
            .find(|(k, _)| *k == key)
            .map_or_else(gpui::transparent_black, |(_, v)| *v)
    }

    /// The drafted value of `key`.
    pub fn value(&self, key: &str) -> Hsla {
        self.edits
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .or_else(|| {
                let drafted = self.drafted.iter().find(|(k, _)| *k == key);
                drafted.map(|(_, v)| *v)
            })
            .unwrap_or_else(gpui::transparent_black)
    }

    /// Sets `key`; the base value drops the edit, except for a colour that
    /// follows another, which is then pinned. An unknown key is ignored.
    pub fn set(&mut self, key: &str, value: Hsla) {
        let Some(&(key, _)) = self.entries.iter().find(|(k, _)| *k == key) else {
            return;
        };
        self.edits.retain(|(k, _)| *k != key);
        if themes::follows_base(&self.base, key)
            || themes::to_hex(value) != themes::to_hex(self.base_value(key))
        {
            self.edits.push((key, value));
        }
        self.drafted = themes::drafted_entries(&self.base, &self.edits);
    }

    pub fn is_changed(&self, key: &str) -> bool {
        self.edits.iter().any(|(k, _)| *k == key)
    }

    pub fn changed_count(&self) -> usize {
        self.edits.len()
    }

    /// Drops every edit.
    pub fn reset(&mut self) {
        self.edits.clear();
        self.drafted = self.entries.clone();
    }

    /// The contrast pill of `token` in `group`.
    pub fn contrast(&self, group: &GroupDef, token: &TokenDef) -> Contrast {
        let ground = match token.against {
            Against::Base if token.key == group.base => return Contrast::Base,
            Against::Base => group.base,
            Against::Key(key) => key,
            Against::None => return Contrast::None,
        };
        let mut colour = self.value(token.key);
        let mut ground = self.value(ground);
        if OVER_BACKGROUND.contains(&token.key) {
            colour = themes::over(colour, self.value("background"));
            ground = themes::over(ground, colour);
        }
        let ratio = themes::contrast(colour, ground);
        if ratio >= token.min {
            Contrast::Pass(ratio)
        } else {
            Contrast::Fail(ratio)
        }
    }

    /// The theme file Save writes.
    pub fn json(&self) -> String {
        themes::to_family_json(&self.base, &self.name, &self.edits)
    }

    /// The lines of [`Self::json`], each with whether it holds an edited key.
    pub fn json_lines(&self) -> Vec<(String, bool)> {
        let mut section = "";
        self.json()
            .lines()
            .map(|line| {
                let trimmed = line.trim_start();
                let key = trimmed
                    .strip_prefix('"')
                    .and_then(|rest| rest.split_once("\":"))
                    .map(|(k, _)| k);
                let changed = match key {
                    Some("parla") if trimmed.ends_with('{') => {
                        section = "parla.";
                        false
                    }
                    Some("syntax") if trimmed.ends_with('{') => {
                        section = "syntax.";
                        false
                    }
                    Some(k) => self.is_changed(&format!("{section}{k}")),
                    None => {
                        if trimmed.starts_with('}') {
                            section = "";
                        }
                        false
                    }
                };
                (line.to_string(), changed)
            })
            .collect()
    }

    /// Writes the theme file into `dir` (made if missing) and returns its path.
    pub fn save(&self, dir: &Path) -> io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(self.file_name());
        std::fs::write(&path, self.json())?;
        Ok(path)
    }
}

/// A hex colour typed in a field: `#` optional, 3, 4, 6 or 8 digits.
pub fn parse_hex_input(text: &str) -> Option<Hsla> {
    let t = text.trim();
    let digits = t.strip_prefix('#').unwrap_or(t);
    if digits.is_empty() {
        return None;
    }
    themes::parse_color(&format!("#{digits}"))
}

/// The file a theme named `name` is saved as: lowercase ASCII letters and
/// digits, runs of anything else as one `-`.
pub fn file_name(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "theme.json".into()
    } else {
        format!("{slug}.json")
    }
}
