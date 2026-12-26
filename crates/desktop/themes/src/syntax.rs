//! The `syntax` block of a theme file: a colour, a font style and a font weight
//! per syntax class, as in a Zed theme.

use gpui::{FontStyle, FontWeight, HighlightStyle, Hsla};
use serde_json::{Map, Value};

use crate::theme_json::parse_color;

/// A class of code a theme can style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxClass {
    Keyword,
    String,
    Function,
    Comment,
    Number,
    Type,
    Variable,
    Property,
    Operator,
    Punctuation,
    Constant,
    Tag,
    Attribute,
}

impl SyntaxClass {
    /// Every class, in the order a theme file is written.
    pub const ALL: [Self; 13] = [
        Self::Keyword,
        Self::String,
        Self::Function,
        Self::Comment,
        Self::Number,
        Self::Type,
        Self::Variable,
        Self::Property,
        Self::Operator,
        Self::Punctuation,
        Self::Constant,
        Self::Tag,
        Self::Attribute,
    ];

    /// The theme file key, `syntax.` included.
    pub fn key(self) -> &'static str {
        match self {
            Self::Keyword => "syntax.keyword",
            Self::String => "syntax.string",
            Self::Function => "syntax.function",
            Self::Comment => "syntax.comment",
            Self::Number => "syntax.number",
            Self::Type => "syntax.type",
            Self::Variable => "syntax.variable",
            Self::Property => "syntax.property",
            Self::Operator => "syntax.operator",
            Self::Punctuation => "syntax.punctuation",
            Self::Constant => "syntax.constant",
            Self::Tag => "syntax.tag",
            Self::Attribute => "syntax.attribute",
        }
    }

    /// The name inside the file's `syntax` block.
    pub fn name(self) -> &'static str {
        &self.key()["syntax.".len()..]
    }
}

/// What a theme file sets for one class; `None` leaves it to the default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClassStyle {
    pub color: Option<Hsla>,
    pub font_style: Option<FontStyle>,
    pub font_weight: Option<FontWeight>,
}

/// The `syntax` block of a theme.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Syntax([ClassStyle; SyntaxClass::ALL.len()]);

impl Syntax {
    pub(crate) fn read(style: &Map<String, Value>) -> Self {
        let block = style.get("syntax");
        Self(SyntaxClass::ALL.map(|class| {
            let Some(entry) = block.and_then(|b| b.get(class.name())) else {
                return ClassStyle::default();
            };
            let text = |key: &str| entry.get(key).and_then(Value::as_str);
            ClassStyle {
                color: text("color").and_then(parse_color),
                font_style: match text("font_style") {
                    Some("normal") => Some(FontStyle::Normal),
                    Some("italic") => Some(FontStyle::Italic),
                    Some("oblique") => Some(FontStyle::Oblique),
                    _ => None,
                },
                font_weight: entry
                    .get("font_weight")
                    .and_then(Value::as_f64)
                    .map(|w| FontWeight((w as f32).clamp(100.0, 900.0))),
            }
        }))
    }

    pub fn get(&self, class: SyntaxClass) -> ClassStyle {
        self.0[class as usize]
    }

    /// The same styles with every set colour passed through `f`.
    pub fn map_colors(mut self, f: impl Fn(Hsla) -> Hsla) -> Self {
        for style in &mut self.0 {
            style.color = style.color.map(&f);
        }
        self
    }

    /// The highlight of `class`. What the theme leaves unset comes from `base`,
    /// the class this text was drawn as before `class` existed; with neither,
    /// the text keeps its own colour. `known` holds the resolved colours of
    /// keyword, string, function, comment, number and type, in that order.
    pub fn highlight(
        &self,
        class: SyntaxClass,
        base: Option<SyntaxClass>,
        known: [Hsla; 6],
    ) -> HighlightStyle {
        let colour = |c: SyntaxClass| known.get(c as usize).copied().or(self.get(c).color);
        let own = self.get(class);
        let under = base.map(|b| self.get(b)).unwrap_or_default();
        HighlightStyle {
            color: colour(class).or_else(|| base.and_then(colour)),
            font_style: own.font_style.or(under.font_style),
            font_weight: own.font_weight.or(under.font_weight),
            ..Default::default()
        }
    }

    /// The `"name": { .. }` lines of a theme file's `syntax` block. `colour`
    /// gives the colour to write for a class, `None` to leave it out; a class
    /// with nothing to write has no line.
    pub(crate) fn lines(&self, colour: impl Fn(SyntaxClass) -> Option<String>) -> Vec<String> {
        SyntaxClass::ALL
            .iter()
            .filter_map(|&class| {
                let style = self.get(class);
                let mut fields = Vec::new();
                if let Some(hex) = colour(class) {
                    fields.push(format!("\"color\": \"{hex}\""));
                }
                if let Some(s) = style.font_style {
                    let s = match s {
                        FontStyle::Normal => "normal",
                        FontStyle::Italic => "italic",
                        FontStyle::Oblique => "oblique",
                    };
                    fields.push(format!("\"font_style\": \"{s}\""));
                }
                if let Some(w) = style.font_weight {
                    fields.push(format!("\"font_weight\": {}", w.0.round() as u32));
                }
                (!fields.is_empty()).then(|| {
                    format!(
                        "          \"{}\": {{ {} }}",
                        class.name(),
                        fields.join(", ")
                    )
                })
            })
            .collect()
    }
}
