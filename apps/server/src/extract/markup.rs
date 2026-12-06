//! A small scanner that reduces HTML and XML to the text between tags. It
//! expands no entity beyond the five predefined ones and numeric references,
//! never fetches or parses a DTD, and skips comments, processing
//! instructions, CDATA-free declarations and (for HTML) script and style.

use super::{Skip, Stop};

/// Elements of HTML whose content is not text for people.
const HTML_SKIP: [&[u8]; 3] = [b"script", b"style", b"template"];
/// Inline HTML elements: no word break around them.
const HTML_INLINE: [&[u8]; 14] = [
    b"a", b"b", b"i", b"u", b"em", b"strong", b"span", b"font", b"code", b"small", b"sub", b"sup",
    b"mark", b"abbr",
];

/// What to take from a document.
#[derive(Clone, Copy)]
pub enum Take {
    /// The text of every element but script, style and template (HTML).
    Html,
    /// All text of an XML document (OpenDocument).
    AllXml,
    /// Only the text inside elements with these local names (Office Open XML
    /// text runs).
    Runs(&'static [&'static str]),
}

/// Elements whose end, or (for line breaks and tabs) start, separates words.
const BREAK_ENDS: [&[u8]; 9] = [
    b"p", b"si", b"row", b"tr", b"h", b"li", b"div", b"br", b"title",
];
const BREAK_STARTS: [&[u8]; 6] = [b"br", b"tab", b"line-break", b"s", b"cr", b"noBreakHyphen"];

pub fn html_to_text(s: &str, stop: Stop<'_>, keep: usize) -> Result<String, Skip> {
    scan(s.as_bytes(), Take::Html, stop, keep)
}

pub fn xml_to_text(b: &[u8], take: Take, stop: Stop<'_>, keep: usize) -> Result<String, Skip> {
    scan(b, take, stop, keep)
}

fn local(name: &[u8]) -> &[u8] {
    name.rsplit(|c| *c == b':').next().unwrap_or(name)
}

fn find(h: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= h.len() {
        return None;
    }
    h[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn find_ci(h: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= h.len() {
        return None;
    }
    h[from..]
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|p| p + from)
}

/// The end of a tag that starts at `i` (`<`): the index of its `>`, quotes
/// respected.
fn tag_end(b: &[u8], i: usize) -> Option<usize> {
    let mut q: Option<u8> = None;
    for (k, c) in b.iter().enumerate().skip(i + 1) {
        match (q, *c) {
            (Some(x), c) if c == x => q = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => q = Some(*c),
            (None, b'>') => return Some(k),
            _ => {}
        }
    }
    None
}

fn entity(name: &[u8]) -> Option<char> {
    match name {
        b"amp" => Some('&'),
        b"lt" => Some('<'),
        b"gt" => Some('>'),
        b"quot" => Some('"'),
        b"apos" => Some('\''),
        b"nbsp" => Some(' '),
        n if n.first() == Some(&b'#') => {
            let s = std::str::from_utf8(&n[1..]).ok()?;
            let v = match s.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => s.parse().ok()?,
            };
            char::from_u32(v).filter(|c| *c != '\0')
        }
        _ => None,
    }
}

/// Appends `text` (raw bytes between tags) with entities decoded.
fn push_text(out: &mut Vec<u8>, text: &[u8]) {
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'&'
            && let Some(end) = text[i + 1..text.len().min(i + 12)]
                .iter()
                .position(|c| *c == b';')
            && let Some(c) = entity(&text[i + 1..i + 1 + end])
        {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            i += end + 2;
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
}

fn scan(b: &[u8], take: Take, stop: Stop<'_>, keep: usize) -> Result<String, Skip> {
    let mut out: Vec<u8> = Vec::new();
    let html = matches!(take, Take::Html);
    let mut depth: usize = 0; // inside a taken element (Runs)
    let mut i = 0;
    let mut next_check = 0usize;
    while i < b.len() {
        // Looked at before the first byte and then about every 64 KiB.
        if i >= next_check {
            if stop() {
                return Err(Skip::Stopped);
            }
            next_check = i + 64 * 1024;
        }
        if out.len() > 4 * keep {
            break; // far more than will be kept
        }
        if b[i] != b'<' {
            let end = b[i..]
                .iter()
                .position(|c| *c == b'<')
                .map_or(b.len(), |p| i + p);
            let on = match take {
                Take::Runs(_) => depth > 0,
                _ => true,
            };
            if on {
                push_text(&mut out, &b[i..end]);
            }
            i = end;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = find(b, i + 4, b"-->").map_or(b.len(), |p| p + 3);
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            let end = find(b, i + 9, b"]]>").unwrap_or(b.len());
            let on = match take {
                Take::Runs(_) => depth > 0,
                _ => true,
            };
            if on {
                out.extend_from_slice(&b[i + 9..end]);
            }
            i = (end + 3).min(b.len());
            continue;
        }
        if rest.starts_with(b"<?") {
            i = find(b, i + 2, b"?>").map_or(b.len(), |p| p + 2);
            continue;
        }
        if rest.starts_with(b"<!") {
            // A declaration; an internal subset in brackets may hold `>`.
            let mut k = i + 2;
            let mut nest = 0usize;
            while k < b.len() {
                match b[k] {
                    b'[' => nest += 1,
                    b']' => nest = nest.saturating_sub(1),
                    b'>' if nest == 0 => break,
                    _ => {}
                }
                k += 1;
            }
            i = (k + 1).min(b.len());
            continue;
        }
        let Some(end) = tag_end(b, i) else {
            break;
        };
        let inner = &b[i + 1..end];
        let closing = inner.first() == Some(&b'/');
        let self_closing = inner.last() == Some(&b'/');
        let body = if closing { &inner[1..] } else { inner };
        let nlen = body
            .iter()
            .position(|c| c.is_ascii_whitespace() || *c == b'/')
            .unwrap_or(body.len());
        let name = &body[..nlen];
        let lname = local(name);
        i = end + 1;
        if html {
            let lower = lname.to_ascii_lowercase();
            if !closing && HTML_SKIP.contains(&lower.as_slice()) && !self_closing {
                let mut close = b"</".to_vec();
                close.extend_from_slice(&lower);
                i = find_ci(b, i, &close)
                    .and_then(|p| tag_end(b, p))
                    .map_or(b.len(), |p| p + 1);
                continue;
            }
            if !HTML_INLINE.contains(&lower.as_slice()) {
                out.push(b' ');
            }
            continue;
        }
        if let Take::Runs(names) = take {
            let hit = names.iter().any(|n| n.as_bytes() == lname);
            if hit && !self_closing {
                if closing {
                    depth = depth.saturating_sub(1);
                } else {
                    depth += 1;
                }
            }
        }
        if (closing && BREAK_ENDS.contains(&lname)) || (!closing && BREAK_STARTS.contains(&lname)) {
            out.push(b' ');
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}
