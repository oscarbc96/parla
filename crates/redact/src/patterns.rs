//! Provider-neutral patterns shared by the redactor and the leak scanner.

use std::sync::LazyLock;

use regex::Regex;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static pattern compiles")
}

/// `Bearer <credential>` header values.
pub static BEARER: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=%-]{8,}"));

pub static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}"));

/// An ID candidate counts as real only with a digit after its first character, which
/// skips plain upper-case words. Synthetic IDs (`T0000001`) have a 7-digit body and
/// are expected not to match the provider's ID shape at all.
pub fn is_real_id(candidate: &str) -> bool {
    candidate.chars().skip(1).any(|c| c.is_ascii_digit())
}

/// Real IDs in `text`: matches of the provider's ID shape `re` that are a whole
/// ASCII-alphanumeric run (so `_`, `-`, `.` and non-ASCII text are boundaries, unlike
/// with `\b`) and pass [`is_real_id`].
pub fn real_ids<'t>(re: &Regex, text: &'t str) -> impl Iterator<Item = regex::Match<'t>> {
    let bytes = text.as_bytes();
    re.find_iter(text).filter(move |m| {
        let before = m.start().checked_sub(1).and_then(|i| bytes.get(i));
        let after = bytes.get(m.end());
        !before.is_some_and(u8::is_ascii_alphanumeric)
            && !after.is_some_and(u8::is_ascii_alphanumeric)
            && is_real_id(m.as_str())
    })
}

/// Email domains that mark an already-synthetic address.
pub fn is_fake_email(email: &str) -> bool {
    let domain = email.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        domain.as_str(),
        "example.test" | "example.com" | "example.org"
    )
}

pub const SECRET_PLACEHOLDER: &str = "REDACTED";

/// An absolute `http(s)` URL; group 1 is the authority (`user@host:port`).
pub static URL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)\bhttps?://([^\s/?#"'`<>\\)\]|]+)[^\s"'`<>\\)\]|]*"#));

/// `"key": "value"` on one line of JSON; group 1 the key, group 2 the (escaped) value.
pub static TEXT_FIELD: LazyLock<Regex> =
    LazyLock::new(|| re(r#""([A-Za-z_]+)"\s*:\s*"((?:[^"\\]|\\.)*)""#));

#[cfg(test)]
mod tests {
    use super::{is_real_id, re, real_ids};

    #[test]
    fn real_ids_need_non_alphanumeric_neighbours() {
        let shape = re(r"[AB][A-Z0-9]{8,10}");
        let found = |text: &str| -> Vec<String> {
            real_ids(&shape, text)
                .map(|m| m.as_str().to_string())
                .collect()
        };
        assert_eq!(found("A024BE7LH_B024BE7LD"), ["A024BE7LH", "B024BE7LD"]);
        assert_eq!(found("k_A024BE7LH-x \u{e9}B024BE7LD\u{e9}").len(), 2);
        assert!(found("XA024BE7LH A024BE7LHx A024BE7LH1234 ABCDEFGHIJ").is_empty());
    }

    #[test]
    fn is_real_id_never_panics_on_odd_candidates() {
        assert!(!is_real_id(""));
        assert!(!is_real_id("\u{e9}ABC"));
        assert!(is_real_id("\u{e9}A1"));
        assert!(is_real_id("T0123"));
        assert!(!is_real_id("TEAM"));
    }
}
