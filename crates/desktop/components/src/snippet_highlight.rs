//! A small syntax highlighter for snippet lines. It is a tokenizer, not a parser: per
//! line it finds comments, strings, numbers, keywords, calls and type names for the
//! common languages. A block comment or multi-line string colours only the line it
//! starts on. Work per line is bounded by [`MAX_LINE_BYTES`].

use std::ops::Range;

use themes::SyntaxClass;

use crate::snippet::Language;

/// Bytes of one line that are highlighted; the rest of a longer line is drawn plain.
pub const MAX_LINE_BYTES: usize = 2_000;

/// How a span was drawn before its class existed: what it keeps while the theme
/// does not set the class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Plain,
    String,
    Function,
    Type,
}

/// What a highlighted span is (`code.*` design tokens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Keyword,
    String,
    Function,
    Comment,
    Number,
    Type,
    Variable,
    Property(Base),
    Operator,
    Punctuation,
    Constant(Base),
    Tag,
    Attribute(Base),
}

impl Class {
    /// The theme's class, and the one to fall back to.
    fn theme(self) -> (SyntaxClass, Option<SyntaxClass>) {
        let (class, base) = match self {
            Self::Keyword => (SyntaxClass::Keyword, Base::Plain),
            Self::String => (SyntaxClass::String, Base::Plain),
            Self::Function => (SyntaxClass::Function, Base::Plain),
            Self::Comment => (SyntaxClass::Comment, Base::Plain),
            Self::Number => (SyntaxClass::Number, Base::Plain),
            Self::Type => (SyntaxClass::Type, Base::Plain),
            Self::Variable => (SyntaxClass::Variable, Base::Plain),
            Self::Property(base) => (SyntaxClass::Property, base),
            Self::Operator => (SyntaxClass::Operator, Base::Plain),
            Self::Punctuation => (SyntaxClass::Punctuation, Base::Plain),
            Self::Constant(base) => (SyntaxClass::Constant, base),
            Self::Tag => (SyntaxClass::Tag, Base::Plain),
            Self::Attribute(base) => (SyntaxClass::Attribute, base),
        };
        let base = match base {
            Base::Plain => None,
            Base::String => Some(SyntaxClass::String),
            Base::Function => Some(SyntaxClass::Function),
            Base::Type => Some(SyntaxClass::Type),
        };
        (class, base)
    }

    /// The theme's highlight of this class (see [`themes::Syntax::highlight`]);
    /// the default highlight leaves the text as it is.
    pub fn highlight_style(
        self,
        syntax: &themes::Syntax,
        known: [gpui::Hsla; 6],
    ) -> gpui::HighlightStyle {
        let (class, base) = self.theme();
        syntax.highlight(class, base, known)
    }

    /// The highlight a token of this class is drawn with, or `None` when it
    /// looks like the text around it and needs no run of its own.
    /// `italic_comments`: comments slant unless the theme says otherwise.
    pub fn drawn_style(
        self,
        syntax: &themes::Syntax,
        known: [gpui::Hsla; 6],
        italic_comments: bool,
    ) -> Option<gpui::HighlightStyle> {
        let mut style = self.highlight_style(syntax, known);
        if italic_comments && self == Self::Comment {
            style.font_style = style.font_style.or(Some(gpui::FontStyle::Italic));
        }
        (style != gpui::HighlightStyle::default()).then_some(style)
    }
}

struct Spec {
    keywords: &'static [&'static str],
    line_comments: &'static [&'static str],
    /// Keywords match whatever the case (SQL).
    fold_case: bool,
    /// A `Capitalised` word is a type.
    types: bool,
    /// A word followed by `(` is a call.
    calls: bool,
    /// `'` opens a string (not in Rust, where it also marks lifetimes).
    single_quote: bool,
    /// A backtick opens a string.
    backtick: bool,
    /// Any other word is a variable.
    variables: bool,
    /// The language id.
    id: &'static str,
}

const C_LIKE: &[&str] = &["//"];
const HASH: &[&str] = &["#"];

fn spec(id: &'static str) -> Option<Spec> {
    let s = |keywords, line_comments, types, calls| Spec {
        keywords,
        line_comments,
        fold_case: false,
        types,
        calls,
        single_quote: true,
        backtick: false,
        variables: !matches!(id, "html" | "css" | "json" | "yaml" | "toml" | "shell"),
        id,
    };
    Some(match id {
        "rust" => Spec {
            single_quote: false,
            ..s(
                &[
                    "as", "async", "await", "break", "const", "continue", "crate", "else", "enum",
                    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                    "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static",
                    "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
                ],
                C_LIKE,
                true,
                true,
            )
        },
        "python" => s(
            &[
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "False", "finally", "for", "from", "if", "import",
                "in", "is", "lambda", "None", "not", "or", "pass", "raise", "return", "True",
                "try", "while", "with", "yield",
            ],
            HASH,
            true,
            true,
        ),
        "javascript" | "typescript" => Spec {
            backtick: true,
            ..s(
                &[
                    "async",
                    "await",
                    "break",
                    "case",
                    "catch",
                    "class",
                    "const",
                    "continue",
                    "default",
                    "else",
                    "export",
                    "extends",
                    "false",
                    "finally",
                    "for",
                    "function",
                    "if",
                    "import",
                    "in",
                    "interface",
                    "let",
                    "new",
                    "null",
                    "of",
                    "return",
                    "switch",
                    "this",
                    "throw",
                    "true",
                    "try",
                    "type",
                    "typeof",
                    "undefined",
                    "var",
                    "while",
                    "yield",
                ],
                C_LIKE,
                true,
                true,
            )
        },
        "go" => Spec {
            backtick: true,
            ..s(
                &[
                    "break",
                    "case",
                    "chan",
                    "const",
                    "continue",
                    "default",
                    "defer",
                    "else",
                    "for",
                    "func",
                    "go",
                    "if",
                    "import",
                    "interface",
                    "map",
                    "nil",
                    "package",
                    "range",
                    "return",
                    "select",
                    "struct",
                    "switch",
                    "type",
                    "var",
                    "true",
                    "false",
                ],
                C_LIKE,
                true,
                true,
            )
        },
        "java" | "csharp" | "c" | "cpp" => s(
            &[
                "abstract",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "do",
                "else",
                "enum",
                "extends",
                "false",
                "final",
                "finally",
                "for",
                "if",
                "implements",
                "import",
                "include",
                "interface",
                "namespace",
                "new",
                "null",
                "package",
                "private",
                "protected",
                "public",
                "return",
                "static",
                "struct",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "using",
                "void",
                "while",
            ],
            C_LIKE,
            true,
            true,
        ),
        "ruby" => s(
            &[
                "alias", "and", "begin", "break", "case", "class", "def", "do", "else", "elsif",
                "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or",
                "require", "rescue", "return", "self", "then", "true", "unless", "until", "when",
                "while", "yield",
            ],
            HASH,
            true,
            false,
        ),
        "shell" => s(
            &[
                "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function",
                "if", "in", "local", "then", "while",
            ],
            HASH,
            false,
            false,
        ),
        "sql" => Spec {
            fold_case: true,
            ..s(
                &[
                    "select", "from", "where", "insert", "into", "values", "update", "set",
                    "delete", "create", "table", "alter", "drop", "join", "left", "right", "inner",
                    "outer", "on", "group", "by", "order", "having", "limit", "and", "or", "not",
                    "null", "as", "distinct", "union", "index", "primary", "key",
                ],
                &["--"],
                false,
                false,
            )
        },
        "kotlin" => s(
            &[
                "as",
                "break",
                "class",
                "continue",
                "do",
                "else",
                "false",
                "for",
                "fun",
                "if",
                "import",
                "in",
                "interface",
                "is",
                "null",
                "object",
                "package",
                "return",
                "super",
                "this",
                "throw",
                "true",
                "try",
                "val",
                "var",
                "when",
                "while",
            ],
            C_LIKE,
            true,
            true,
        ),
        "swift" => s(
            &[
                "as",
                "break",
                "case",
                "class",
                "continue",
                "defer",
                "else",
                "enum",
                "extension",
                "false",
                "for",
                "func",
                "guard",
                "if",
                "import",
                "in",
                "init",
                "let",
                "nil",
                "protocol",
                "return",
                "self",
                "static",
                "struct",
                "switch",
                "throw",
                "true",
                "try",
                "var",
                "where",
                "while",
            ],
            C_LIKE,
            true,
            true,
        ),
        "php" => s(
            &[
                "as",
                "break",
                "case",
                "class",
                "const",
                "continue",
                "echo",
                "else",
                "elseif",
                "extends",
                "false",
                "for",
                "foreach",
                "function",
                "if",
                "namespace",
                "new",
                "null",
                "private",
                "protected",
                "public",
                "return",
                "static",
                "switch",
                "true",
                "use",
                "while",
            ],
            &["//", "#"],
            true,
            true,
        ),
        "html" | "css" => s(&[], &[], false, false),
        "json" => s(&["true", "false", "null"], &[], false, false),
        "yaml" | "toml" => s(&["true", "false", "null"], HASH, false, false),
        _ => return None,
    })
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `MAX_SIZE` and the like.
fn is_screaming(word: &str) -> bool {
    word.len() > 1
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && !word.bytes().any(|b| b.is_ascii_lowercase())
}

/// The class of the word at `range`, which is not a keyword.
fn word_class(spec: &Spec, text: &str, range: Range<usize>, in_tag: bool) -> Option<Class> {
    let word = &text[range.clone()];
    let before = text[..range.start].trim_end();
    let after = &text[range.end..];
    let next = after.trim_start();
    let call = spec.calls && next.starts_with('(');
    let capital = spec.types && word.starts_with(|c: char| c.is_ascii_uppercase());
    let base = if call {
        Base::Function
    } else if capital {
        Base::Type
    } else {
        Base::Plain
    };
    // `name:` that opens a line or follows `{` or `;`.
    let key = || {
        next.strip_prefix(':')
            .is_some_and(|r| r.is_empty() || r.starts_with(' '))
    };
    match spec.id {
        "html" => {
            let glued = &text[..range.start];
            return if glued.ends_with('<') || glued.ends_with("</") {
                Some(Class::Tag)
            } else if in_tag || next.starts_with("=\"") || next.starts_with("='") {
                Some(Class::Attribute(Base::Plain))
            } else {
                None
            };
        }
        "rust" if before.ends_with("#[") || before.ends_with("#![") => {
            return Some(Class::Attribute(base));
        }
        "python" | "java" | "javascript" | "typescript" | "kotlin" | "swift"
            if text[..range.start].ends_with('@') =>
        {
            return Some(Class::Attribute(base));
        }
        // A macro is not a variable; a capitalised one keeps its type colour.
        "rust" if after.starts_with('!') && !after.starts_with("!=") => {
            return capital.then_some(Class::Type);
        }
        _ => {}
    }
    if call {
        return Some(Class::Function);
    }
    if is_screaming(word) {
        return Some(Class::Constant(base));
    }
    let property = match spec.id {
        "css" => (before.is_empty() || before.ends_with(['{', ';'])) && key(),
        "yaml" => matches!(before.trim_start(), "" | "-") && key(),
        "toml" => before.is_empty() && next.starts_with('='),
        _ => before.ends_with('.') && !before.ends_with(".."),
    };
    if property {
        Some(Class::Property(base))
    } else if capital {
        Some(Class::Type)
    } else if spec.variables
        || (spec.id == "shell"
            && (before.ends_with('$') || before.ends_with("${") || after.starts_with('=')))
    {
        Some(Class::Variable)
    } else {
        None
    }
}

/// The highlighted spans of `line`, in order and not overlapping. Empty for plain text and
/// for languages without a tokenizer.
pub fn highlight(lang: &Language, line: &str) -> Vec<(Range<usize>, Class)> {
    highlight_within(lang, line, MAX_LINE_BYTES)
}

/// [`highlight`] of the first `max` bytes of `line` (the code viewer colours
/// as much of a line as it draws).
pub fn highlight_within(lang: &Language, line: &str, max: usize) -> Vec<(Range<usize>, Class)> {
    let Some(spec) = spec(lang.id) else {
        return Vec::new();
    };
    let mut end = line.len().min(max);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let text = &line[..end];
    let b = text.as_bytes();
    let mut out: Vec<(Range<usize>, Class)> = Vec::new();
    // Inside an HTML tag opened on this line.
    let mut in_tag = false;
    let html = spec.id == "html";
    let hyphenated = html || spec.id == "css";
    let mut i = 0;
    while i < b.len() {
        let rest = &text[i..];
        if spec.line_comments.iter().any(|c| rest.starts_with(c)) {
            out.push((i..b.len(), Class::Comment));
            break;
        }
        let c = b[i];
        let quote = match c {
            b'"' => true,
            b'\'' if spec.single_quote => true,
            b'`' if spec.backtick => true,
            // A Rust char literal closes within a few bytes; a lifetime does not.
            b'\'' => b[i + 1..].iter().take(4).any(|&x| x == b'\''),
            _ => false,
        };
        if quote {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let j = (j + 1).min(b.len());
            // A JSON key is a property.
            let class = if spec.id == "json" && text[j..].trim_start().starts_with(':') {
                Class::Property(Base::String)
            } else {
                Class::String
            };
            out.push((i..j, class));
            i = j;
        } else if c.is_ascii_digit() && (i == 0 || !is_ident(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') {
                j += 1;
            }
            out.push((i..j, Class::Number));
            i = j;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut j = i + 1;
            while j < b.len()
                && (is_ident(b[j])
                    || (hyphenated
                        && b[j] == b'-'
                        && b.get(j + 1).is_some_and(u8::is_ascii_alphabetic)))
            {
                j += 1;
            }
            let word = &text[i..j];
            let is_kw = if spec.fold_case {
                spec.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
            } else {
                spec.keywords.contains(&word)
            };
            if is_kw {
                out.push((i..j, Class::Keyword));
            } else if let Some(class) = word_class(&spec, text, i..j, in_tag) {
                in_tag |= class == Class::Tag;
                out.push((i..j, class));
            }
            i = j;
        } else {
            // In HTML only a tag's own marks are code; the rest is prose.
            let opens = html
                && c == b'<'
                && b.get(i + 1)
                    .is_some_and(|&n| n == b'/' || n.is_ascii_alphabetic());
            let mark = if html && !in_tag && !opens {
                None
            } else if b"()[]{},;.:".contains(&c) || (html && b"<>/".contains(&c)) {
                Some(Class::Punctuation)
            } else if b"+-*/%=<>!&|^~?".contains(&c) {
                Some(Class::Operator)
            } else {
                None
            };
            in_tag = opens || (in_tag && c != b'>');
            // Step over one whole character.
            let len = rest.chars().next().map_or(1, char::len_utf8);
            if let Some(class) = mark {
                match out.last_mut() {
                    Some((r, last)) if *last == class && r.end == i => r.end += len,
                    _ => out.push((i..i + len, class)),
                }
            }
            i += len;
        }
    }
    out
}
