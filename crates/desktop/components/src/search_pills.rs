//! The filters of a search query that show as pills in the field: which
//! words are complete filters, and taking them out of the free text.

use std::ops::Range;

/// Whether `token` (one of [`domain::query_tokens`]) is a whole, well formed
/// filter. Quoted text, `-word`, a bare `in:` and a bad date are not.
pub(crate) fn is_pill(token: &str) -> bool {
    if !token.matches('"').count().is_multiple_of(2) {
        return false;
    }
    let p = domain::parse_query(token);
    p.text.is_empty() && p.warnings.is_empty()
}

/// The last filter of `text` that becomes a pill, with the range to take out
/// of the text: the filter and the space after it (before it, at the end).
/// A filter is complete when a space follows it, or, with `whole` (a pasted
/// or given query), also at the end.
pub(crate) fn next_pill(text: &str, whole: bool) -> Option<(&str, Range<usize>)> {
    let token = domain::query_tokens(text).into_iter().rev().find(|t| {
        let end = t.as_ptr() as usize - text.as_ptr() as usize + t.len();
        (whole || end < text.len()) && is_pill(t)
    })?;
    let start = token.as_ptr() as usize - text.as_ptr() as usize;
    let end = start + token.len();
    let rest = &text[end..];
    let after = rest.len() - rest.trim_start().len();
    let start = if after == rest.len() && (whole || rest.is_empty()) {
        text[..start].trim_end().len()
    } else {
        start
    };
    Some((token, start..end + after))
}

/// One filter shown as a pill, with its display text built once.
pub(crate) struct Pill {
    /// As typed, so the query keeps its spelling.
    pub token: String,
    /// The filter, lower case with its colon (`in:`).
    pub prefix: String,
}

impl Pill {
    pub(crate) fn new(token: &str) -> Self {
        let prefix = token
            .split_once(':')
            .map_or_else(String::new, |(k, _)| format!("{}:", k.to_ascii_lowercase()));
        Self {
            token: token.to_string(),
            prefix,
        }
    }

    /// The value, unquoted.
    pub(crate) fn value(&self) -> &str {
        let v = &self.token[self.prefix.len().min(self.token.len())..];
        let v = v.strip_prefix('"').unwrap_or(v);
        v.strip_suffix('"').unwrap_or(v)
    }
}
