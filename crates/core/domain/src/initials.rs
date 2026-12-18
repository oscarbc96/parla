//! The initials a workspace badge shows, shared by every app (the desktop
//! badge, the mobile workspace list).

/// Up to two initials: the first letters of the first two words, or the first
/// two letters of a single word. `?` for an empty name.
pub fn initials(name: &str) -> String {
    let mut words = name
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric));
    let first = words.next();
    let second = words.next();
    let pick = |w: &str, n: usize| -> String {
        w.chars().filter(|c| c.is_alphanumeric()).take(n).collect()
    };
    let s = match (first, second) {
        (Some(a), Some(b)) => format!("{}{}", pick(a, 1), pick(b, 1)),
        (Some(a), None) => pick(a, 2),
        _ => String::new(),
    };
    if s.is_empty() {
        "?".into()
    } else {
        s.to_uppercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_cases() {
        assert_eq!(initials("Acme Corp"), "AC");
        assert_eq!(initials("acme"), "AC");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("Acme - Corp Inc"), "AC");
        assert_eq!(initials("x"), "X");
    }
}
