//! Matching a query against a message's plain text: the same terms, token
//! split and snippet as the SQLite store's full-text search, evaluated one row
//! at a time (the scan is bounded by the caller; a token index is a later
//! step).

use std::sync::Arc;

struct Term {
    text: String,
    prefix: bool,
    phrase: bool,
}

fn parse(user: &str) -> Vec<Term> {
    let mut out = Vec::new();
    let mut chars = user.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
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
                });
            }
        }
    }
    out
}

/// Lowercased, accent-folded alphanumeric runs of `s`.
fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| domain::fold_diacritics(t).to_lowercase())
}

/// A parsed query: every term must match (as in the SQLite store).
pub struct Matcher {
    terms: Vec<(Vec<String>, bool)>,
}

impl Matcher {
    /// `None` when there is nothing to search for.
    pub fn new(user: &str) -> Option<Self> {
        let terms: Vec<(Vec<String>, bool)> = parse(user)
            .into_iter()
            .filter_map(|t| {
                let toks: Vec<String> = tokens(&t.text).collect();
                (!toks.is_empty()).then_some((toks, t.prefix && !t.phrase))
            })
            .collect();
        (!terms.is_empty()).then_some(Self { terms })
    }

    /// How many times the terms occur in `plain`, or `None` when a term is missing.
    pub fn score(&self, plain: &str) -> Option<f64> {
        let hay: Vec<String> = tokens(plain).collect();
        let mut total = 0usize;
        for (toks, prefix) in &self.terms {
            let n = occurrences(&hay, toks, *prefix);
            if n == 0 {
                return None;
            }
            total += n;
        }
        Some(total as f64)
    }

    /// The 12 words of `plain` around the first word matching a term.
    pub fn snippet(&self, plain: &str) -> Arc<str> {
        const WORDS: usize = 12;
        let words: Vec<&str> = plain.split_whitespace().collect();
        let at = words
            .iter()
            .position(|w| {
                tokens(w).any(|n| {
                    self.terms.iter().any(|(t, prefix)| {
                        t.first().is_some_and(|f| {
                            n == *f || (*prefix && t.len() == 1 && n.starts_with(f.as_str()))
                        })
                    })
                })
            })
            .unwrap_or(0);
        let start = at.saturating_sub(WORDS / 2);
        Arc::from(words[start..(start + WORDS).min(words.len())].join(" "))
    }
}

fn occurrences(hay: &[String], term: &[String], prefix: bool) -> usize {
    if term.len() > hay.len() {
        return 0;
    }
    (0..=hay.len() - term.len())
        .filter(|&i| {
            term.iter().enumerate().all(|(j, t)| {
                let h = &hay[i + j];
                if prefix && j + 1 == term.len() {
                    h.starts_with(t.as_str())
                } else {
                    h == t
                }
            })
        })
        .count()
}

/// The snippet of a hit with no text to find: the first 12 words.
pub fn lead(plain: &str) -> Arc<str> {
    Arc::from(
        plain
            .split_whitespace()
            .take(12)
            .collect::<Vec<_>>()
            .join(" "),
    )
}
