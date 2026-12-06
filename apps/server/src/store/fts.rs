//! Full-text search on PostgreSQL: `tsvector` columns with GIN indexes
//! (see the `search_fts`, `documents_fts`, `lists_fts` and `list_rows_fts`
//! tables of the PostgreSQL schema). The SQLite code searches with FTS5; the
//! callers branch on the connection's dialect and use these helpers, so the
//! two engines are not bridged by statement translation.

/// The words of a text, as the `simple` text search configuration sees them
/// (lower case, split at anything that is not a letter or digit).
fn lexemes(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(fold)
        .collect()
}

/// Lower case with Latin accents removed: the same fold as the SQL function
/// `search_fold`, so queries and indexed text agree.
fn fold(w: &str) -> String {
    const FROM: &str = "áàâäãåāăąçćčďéèêëēėęěíìîïīįłñńňóòôöõøōőřśšťúùûüūůűųýÿźżž";
    const TO: &str = "aaaaaaaaacccdeeeeeeeeiiiiiilnnnoooooooorsstuuuuuuuuyyzzz";
    w.to_lowercase()
        .chars()
        .map(|c| match FROM.chars().position(|f| f == c) {
            Some(k) => TO.chars().nth(k).unwrap_or(c),
            None => c,
        })
        .collect()
}

fn lit(w: &str) -> String {
    format!("'{}'", w.replace('\\', "\\\\").replace('\'', "''"))
}

/// Turns the FTS5 expression of `parse_q` (`"a" AND "b c" AND "d"* NOT "e"`)
/// into `to_tsquery('simple', ..)` text: terms are ANDed, a phrase is a chain
/// of adjacent words, a trailing `*` is a prefix match, `NOT` excludes.
pub(crate) fn tsquery(expr: &str) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    let (mut pos, mut neg): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut negate = false;
    while i < chars.len() {
        if chars[i] == '"' {
            let mut j = i + 1;
            let mut text = String::new();
            while j < chars.len() {
                if chars[j] == '"' {
                    if chars.get(j + 1) == Some(&'"') {
                        text.push('"');
                        j += 2;
                        continue;
                    }
                    break;
                }
                text.push(chars[j]);
                j += 1;
            }
            let prefix = chars.get(j + 1) == Some(&'*');
            let words = lexemes(&text);
            if !words.is_empty() {
                let last = words.len() - 1;
                let term = words
                    .iter()
                    .enumerate()
                    .map(|(k, w)| {
                        if prefix && k == last {
                            format!("{}:*", lit(w))
                        } else {
                            lit(w)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" <-> ");
                if negate {
                    neg.push(format!("!({term})"));
                } else {
                    pos.push(format!("({term})"));
                }
            }
            negate = false;
            i = j + 1 + usize::from(prefix);
        } else {
            let rest: String = chars[i..].iter().take(4).collect();
            if rest.starts_with("NOT ") {
                negate = true;
            }
            i += 1;
        }
    }
    pos.extend(neg);
    pos.join(" & ")
}

/// The highlight options: the markers `char(2)` and `char(3)` around a hit,
/// which the callers strip or keep as they do for SQLite's `snippet`.
pub(crate) const HEADLINE_OPTS: &str =
    "'StartSel=' || chr(2) || ', StopSel=' || chr(3) || ', MaxWords=14, MinWords=3, ShortWord=0'";

/// `ts_headline` without markers, a plain excerpt.
pub(crate) fn plain_headline(config_col: &str, q: &str) -> String {
    format!(
        "replace(replace(ts_headline('simple', {config_col}, {q}, {HEADLINE_OPTS}), chr(2), ''), chr(3), '')"
    )
}

#[cfg(test)]
mod tests {
    use super::tsquery;

    #[test]
    fn expressions() {
        assert_eq!(
            tsquery("\"hello\" AND \"big dog\"*"),
            "('hello') & ('big' <-> 'dog':*)"
        );
        assert_eq!(tsquery("\"a\" NOT \"b\""), "('a') & !('b')");
    }
}
