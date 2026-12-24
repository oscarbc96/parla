//! The language tag on a code fence (```` ```json ````): the one list of tags
//! providers, the composer and the renderer agree on.

/// The canonical id of the language `tag` names, whatever its case; `None` for
/// anything else.
pub fn language_id(tag: &str) -> Option<&'static str> {
    const TAGS: &[(&str, &[&str])] = &[
        ("text", &["text", "txt", "plaintext"]),
        ("rust", &["rust", "rs"]),
        ("python", &["python", "py", "python3"]),
        ("javascript", &["javascript", "js", "jsx", "mjs", "cjs"]),
        ("typescript", &["typescript", "ts", "tsx"]),
        ("go", &["go", "golang"]),
        ("java", &["java"]),
        ("c", &["c", "h"]),
        ("cpp", &["cpp", "c++", "cc", "cxx", "hpp"]),
        ("csharp", &["csharp", "cs", "c#"]),
        ("ruby", &["ruby", "rb"]),
        ("shell", &["shell", "sh", "bash", "zsh"]),
        ("sql", &["sql"]),
        ("json", &["json", "json5", "jsonc"]),
        ("yaml", &["yaml", "yml"]),
        ("toml", &["toml"]),
        ("html", &["html", "htm", "xml"]),
        ("css", &["css", "scss"]),
        ("markdown", &["markdown", "md"]),
        ("diff", &["diff", "patch"]),
        ("kotlin", &["kotlin", "kt", "kts"]),
        ("swift", &["swift"]),
        ("php", &["php"]),
    ];
    TAGS.iter()
        .find(|(_, tags)| tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
        .map(|(id, _)| *id)
}

/// Splits what follows an opening fence into its language and its code: a known
/// tag alone on the fence's line, with code after it. Anything else is all code.
pub fn split(code: &str) -> (Option<&'static str>, &str) {
    if let Some((first, rest)) = code.split_once('\n')
        && !rest.is_empty()
        && let Some(id) = language_id(first.trim_end())
    {
        return (Some(id), rest);
    }
    (None, code)
}
