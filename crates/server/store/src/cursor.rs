//! Page cursors: the resume key as lower-case hex, opaque to clients.

/// The cursor for the resume key `s`.
pub(crate) fn encode(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The resume key of cursor `s`; `None` when it is not one of ours.
pub(crate) fn decode(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&s[k..k + 2], 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn a_cursor_round_trips() {
        let key = "caf\u{e9}\u{1}42";
        assert_eq!(decode(&encode(key)).as_deref(), Some(key));
    }

    #[test]
    fn a_malformed_cursor_is_refused() {
        for bad in ["6", "616", "zz", "\u{e9}", "ff"] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }
}
