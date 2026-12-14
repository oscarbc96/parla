//! Matching a query against a message's plain text: the same terms, token
//! split and snippet as the SQLite store's full-text search, evaluated one row
//! at a time, and the tokens a row is indexed under (the token index only
//! narrows the rows to evaluate; [`Matcher::score`] decides).

use std::collections::BTreeSet;
use std::sync::Arc;

struct Term {
    text: String,
    prefix: bool,
    phrase: bool,
    /// A leading `-` before an alphanumeric or a quote: exclude.
    negated: bool,
}

fn parse(user: &str) -> Vec<Term> {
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

/// Lowercased, accent-folded alphanumeric runs of `s`.
fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| domain::fold_diacritics(t).to_lowercase())
}

/// Longest token (in characters) the index keeps; a longer one is cut, and a
/// query token is cut the same way, so the index returns a superset.
pub const TOKEN_MAX_CHARS: usize = 32;

/// Most distinct tokens one row is indexed under. A row with more is left out
/// of the index (and searched through the `unindexed` fallback), so an index
/// entry set is always complete or absent, never partial.
pub const TOKENS_PER_MESSAGE_MAX: usize = 512;

fn cut(t: &str) -> String {
    t.chars().take(TOKEN_MAX_CHARS).collect()
}

/// The distinct (cut) tokens of `plain`, or `None` over
/// [`TOKENS_PER_MESSAGE_MAX`].
pub fn index_tokens(plain: &str) -> Option<Vec<String>> {
    let mut set = BTreeSet::new();
    for t in tokens(plain) {
        set.insert(cut(&t));
        if set.len() > TOKENS_PER_MESSAGE_MAX {
            return None;
        }
    }
    Some(set.into_iter().collect())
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
            .filter(|t| !t.negated)
            .filter_map(|t| {
                let toks: Vec<String> = tokens(&t.text).collect();
                (!toks.is_empty()).then_some((toks, t.prefix && !t.phrase))
            })
            .collect();
        (!terms.is_empty()).then_some(Self { terms })
    }

    /// The token every matching row is indexed under: the longest first token
    /// of the terms that are not prefixes (the rarest guess), else the longest
    /// prefix (the flag says it is a prefix). Cut like the indexed tokens.
    pub fn index_token(&self) -> (String, bool) {
        let longest = |prefix: bool| {
            self.terms
                .iter()
                .filter(|(toks, p)| (toks.len() > 1 || !*p) != prefix)
                .map(|(toks, _)| cut(&toks[0]))
                .max_by_key(|t| t.chars().count())
        };
        match longest(false) {
            Some(t) => (t, false),
            None => (longest(true).unwrap_or_default(), true),
        }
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

/// The negated terms of a query (`-word`, `-"a phrase"`): a row containing
/// any of them is left out.
pub struct Exclusions {
    terms: Vec<(Vec<String>, bool)>,
}

impl Exclusions {
    pub fn new(user: &str) -> Self {
        let terms = parse(user)
            .into_iter()
            .filter(|t| t.negated)
            .filter_map(|t| {
                let toks: Vec<String> = tokens(&t.text).collect();
                (!toks.is_empty()).then_some((toks, t.prefix && !t.phrase))
            })
            .collect();
        Self { terms }
    }

    /// Whether `plain` contains one of the negated terms.
    pub fn hits(&self, plain: &str) -> bool {
        if self.terms.is_empty() {
            return false;
        }
        let hay: Vec<String> = tokens(plain).collect();
        self.terms
            .iter()
            .any(|(toks, prefix)| occurrences(&hay, toks, *prefix) > 0)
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
