//! The terms of a search query and the token split of a message's text, shared
//! by the store backends so they find the same messages.

/// One term of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub text: String,
    /// A trailing `*`: matches any token starting with `text`.
    pub prefix: bool,
    /// A quoted phrase.
    pub phrase: bool,
    /// A leading `-` before an alphanumeric or a quote: exclude.
    pub negated: bool,
}

/// The terms of what the user typed, in order.
pub fn parse(user: &str) -> Vec<Term> {
    let mut out = Vec::new();
    let mut chars = user.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut negated = false;
        if c == '-' {
            let mut ahead = chars.clone();
            ahead.next();
            if ahead
                .peek()
                .is_some_and(|n| n.is_alphanumeric() || *n == '"')
            {
                chars.next();
                negated = true;
            }
        }
        let c = chars.peek().copied().unwrap_or(' ');
        if c == '"' {
            chars.next();
            let mut s = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                s.push(c);
            }
            if !s.trim().is_empty() {
                out.push(Term {
                    text: s,
                    prefix: false,
                    phrase: true,
                    negated,
                });
            }
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                s.push(c);
                chars.next();
            }
            let prefix = s.ends_with('*');
            if prefix {
                s.pop();
            }
            if !s.is_empty() {
                out.push(Term {
                    text: s,
                    prefix,
                    phrase: false,
                    negated,
                });
            }
        }
    }
    out
}

/// Lowercased, accent-folded alphanumeric runs of `s`: the same split the
/// SQLite full-text index (unicode61) makes, so `well-known` is `well` + `known`.
pub fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| domain::fold_diacritics(t).to_lowercase())
}
