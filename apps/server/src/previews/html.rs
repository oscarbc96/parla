//! A small tolerant tokenizer for the head of an HTML page: Open Graph,
//! Twitter-card and plain `<title>` / `description` metadata. It never builds
//! a tree and never executes or resolves anything.

/// What a page says about itself, sanitised to plain text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub title: Option<String>,
    pub description: Option<String>,
    pub site: Option<String>,
    /// As written in the page (maybe relative); the caller resolves it.
    pub image: Option<String>,
}

pub const TITLE_MAX: usize = 150;
pub const DESCRIPTION_MAX: usize = 300;
pub const SITE_MAX: usize = 80;
const URL_MAX: usize = 2048;

/// Collapses whitespace, drops control characters and angle brackets (the
/// result is text, never markup), and cuts at `max` characters.
pub fn clean_text(s: &str, max: usize) -> Option<String> {
    let s = strip_tags(s);
    let s = s.as_str();
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if c == '<' || c == '>' {
            continue;
        }
        if c.is_whitespace() || c == '\u{a0}' {
            space = !out.is_empty();
            continue;
        }
        if c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        if out.chars().count() >= max {
            break;
        }
    }
    let out = out.trim().to_owned();
    if out.is_empty() { None } else { Some(out) }
}

/// Removes anything that looks like a tag (`<` to the next `>`).
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth_open = false;
    for c in s.chars() {
        match c {
            '<' => depth_open = true,
            '>' if depth_open => depth_open = false,
            _ if depth_open => {}
            c => out.push(c),
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => name.strip_prefix('#').and_then(|n| {
                    let v = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse().ok(),
                    };
                    v.and_then(char::from_u32)
                }),
            };
            ch.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Tag<'a> {
    name: String,
    attrs: Vec<(String, String)>,
    end: usize,
    _src: &'a str,
}

/// Parses the tag starting at `s[0] == '<'`. Returns `None` for a stray `<`.
fn parse_tag(s: &str) -> Option<Tag<'_>> {
    let b = s.as_bytes();
    let mut i = 1;
    let closing = b.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let ns = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b':') {
        i += 1;
    }
    if i == ns {
        return None;
    }
    let mut name = s[ns..i].to_ascii_lowercase();
    if closing {
        name.insert(0, '/');
    }
    let mut attrs = vec![];
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            return Some(Tag {
                name,
                attrs,
                end: b.len(),
                _src: s,
            });
        }
        if b[i] == b'>' {
            i += 1;
            break;
        }
        let ks = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let key = s[ks..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                val = decode_entities(&s[vs..i]);
                i = (i + 1).min(b.len());
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                val = decode_entities(&s[vs..i]);
            }
        }
        if !key.is_empty() && attrs.len() < 32 {
            attrs.push((key, val));
        }
    }
    Some(Tag {
        name,
        attrs,
        end: i,
        _src: s,
    })
}

/// Reads the metadata of `html` (bytes read from a page, any encoding: invalid
/// UTF-8 is replaced).
pub fn parse(bytes: &[u8]) -> Meta {
    let text = String::from_utf8_lossy(bytes);
    let s: &str = &text;
    let mut og = Meta::default();
    let mut tw = Meta::default();
    let mut plain = Meta::default();
    let mut page_title: Option<String> = None;
    let mut i = 0;
    while let Some(off) = s[i..].find('<') {
        i += off;
        let rest = &s[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        let Some(tag) = parse_tag(rest) else {
            i += 1;
            continue;
        };
        i += tag.end.max(1);
        let attr = |k: &str| {
            tag.attrs
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        match tag.name.as_str() {
            "script" | "style" | "noscript" | "template" => {
                let close = format!("</{}", tag.name);
                let lower_rest = s[i..].to_ascii_lowercase();
                i += lower_rest.find(&close).unwrap_or(lower_rest.len());
            }
            "title" if page_title.is_none() => {
                let end = s[i..].find('<').unwrap_or(s.len() - i);
                page_title = clean_text(&decode_entities(&s[i..i + end]), TITLE_MAX);
                i += end;
            }
            "meta" => {
                let key = attr("property")
                    .or_else(|| attr("name"))
                    .map(str::to_ascii_lowercase);
                let (Some(key), Some(content)) = (key, attr("content")) else {
                    continue;
                };
                let slot = if key.starts_with("og:") {
                    &mut og
                } else if key.starts_with("twitter:") {
                    &mut tw
                } else {
                    &mut plain
                };
                match key.as_str() {
                    "og:title" | "twitter:title" if slot.title.is_none() => {
                        slot.title = clean_text(content, TITLE_MAX)
                    }
                    "og:description" | "twitter:description" | "description"
                        if slot.description.is_none() =>
                    {
                        slot.description = clean_text(content, DESCRIPTION_MAX)
                    }
                    "og:site_name" | "twitter:site" if slot.site.is_none() => {
                        slot.site = clean_text(content, SITE_MAX)
                    }
                    "og:image"
                    | "og:image:url"
                    | "og:image:secure_url"
                    | "twitter:image"
                    | "twitter:image:src"
                        if slot.image.is_none() =>
                    {
                        let c = content.trim();
                        if !c.is_empty() && c.len() <= URL_MAX {
                            slot.image = Some(c.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            "/head" | "body" => break,
            _ => {}
        }
    }
    Meta {
        title: og.title.or(tw.title).or(page_title),
        description: og.description.or(tw.description).or(plain.description),
        site: og.site,
        image: og.image.or(tw.image),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_graph_wins_over_twitter_and_title() {
        let m = parse(
            br#"<html><head><title>Plain</title>
            <meta name="twitter:title" content="Tw">
            <meta property="og:title" content="Og &amp; co">
            <meta property='og:description' content='A  long
              description'>
            <meta property="og:site_name" content="Example">
            <meta property="og:image" content="/img/a.png"></head><body><title>no</title>"#,
        );
        assert_eq!(m.title.as_deref(), Some("Og & co"));
        assert_eq!(m.description.as_deref(), Some("A long description"));
        assert_eq!(m.site.as_deref(), Some("Example"));
        assert_eq!(m.image.as_deref(), Some("/img/a.png"));
    }

    #[test]
    fn falls_back_to_title_and_description() {
        let m = parse(b"<TITLE>  Hello\n world </TITLE><meta name=description content=plain>");
        assert_eq!(m.title.as_deref(), Some("Hello world"));
        assert_eq!(m.description.as_deref(), Some("plain"));
    }

    #[test]
    fn markup_and_controls_never_survive() {
        let m = parse(
            b"<meta property=og:title content='&lt;script&gt;alert(1)&lt;/script&gt;\x01hi\xe2\x80\xae'>",
        );
        let t = m.title.unwrap();
        assert!(!t.contains('<') && !t.contains('>'));
        assert!(!t.contains('\u{202e}') && !t.contains('\u{1}'));
        assert!(t.ends_with("hi"));
    }

    #[test]
    fn scripts_comments_and_garbage_are_skipped() {
        let m = parse(
            b"<!-- <title>no</title> --><script>var a='<title>no</title>';</script><<<>><meta property=og:title content=yes><",
        );
        assert_eq!(m.title.as_deref(), Some("yes"));
    }

    #[test]
    fn lengths_are_capped() {
        let long = "x".repeat(5000);
        let m = parse(format!("<meta property=og:description content=\"{long}\">").as_bytes());
        assert_eq!(m.description.unwrap().chars().count(), DESCRIPTION_MAX);
    }

    #[test]
    fn empty_page_has_no_meta() {
        assert_eq!(parse(b""), Meta::default());
        assert_eq!(parse(b"<html><body>hi"), Meta::default());
    }
}
