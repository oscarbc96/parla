//! A canvas's HTML download (`docs/providers/slack/web-client/canvas.md`) into
//! neutral rich text. A small tolerant tokenizer builds a tree; the walker maps
//! the tags it knows and descends into the ones it does not. The rich shapes
//! (lists, checklists, mentions, images, quotes, code, tables) are assumed
//! Quip-style and not yet verified against a capture. Never panics.

use std::sync::Arc;

use domain::{
    Block, ConversationId, ImageRef, Inline, ListStyle, RemoteUrl, RichText, Style, UserId,
};

/// Open elements past this depth are dropped (their children join the parent).
const MAX_DEPTH: usize = 200;

enum Node {
    Text(String),
    Element(Element),
}

struct Element {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn has_class(&self, f: impl Fn(&str) -> bool) -> bool {
        self.attr("class")
            .is_some_and(|c| c.split_ascii_whitespace().any(f))
    }
}

/// Canvas HTML into rich text.
pub fn canvas_to_rich(html: &str) -> RichText {
    let root = parse(html);
    let mut out = Vec::new();
    blocks_of(&root, 0, &mut out);
    RichText { blocks: out.into() }
}

// ---- tokenizer and tree ----

const VOID: &[&str] = &[
    "br", "hr", "img", "input", "meta", "link", "wbr", "col", "source", "area", "base", "embed",
    "param", "track",
];
const SKIP: &[&str] = &["script", "style", "title", "template"];
const BLOCKISH: &[&str] = &[
    "div",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "blockquote",
    "table",
    "hr",
    "section",
    "article",
];

fn parse(html: &str) -> Vec<Node> {
    let b = html.as_bytes();
    let mut i = 0;
    // stack[0] is the root.
    let mut stack: Vec<Element> = vec![Element {
        tag: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut text_start = 0;
    // Where the next `>` is (`Some(None)`: there is none), so a run of broken
    // end tags does not rescan the rest of the input each time.
    let mut gt: Option<Option<usize>> = None;
    macro_rules! flush_text {
        ($end:expr) => {
            if $end > text_start {
                let t = decode(&html[text_start..$end]);
                push_text(&mut stack, t);
            }
        };
    }
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            flush_text!(i);
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            text_start = i;
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            flush_text!(i);
            i += rest.find('>').map_or(rest.len(), |e| e + 1);
            text_start = i;
        } else if rest.starts_with("</") {
            let Some(gt_at) = next_gt(html, i, &mut gt) else {
                // No `>` anywhere after: the rest is text.
                i = b.len();
                continue;
            };
            let end = gt_at - i;
            let raw = rest[2..end].trim();
            if raw.is_empty()
                || raw.len() > MAX_TAG_NAME
                || !raw.bytes().all(|c| c.is_ascii_alphanumeric())
            {
                i += 1;
                continue;
            }
            let name = raw.to_ascii_lowercase();
            flush_text!(i);
            close(&mut stack, &name);
            i += end + 1;
            text_start = i;
        } else if rest.len() > 1 && rest.as_bytes()[1].is_ascii_alphabetic() {
            let Some((end, tag, attrs, self_close)) = open_tag(rest) else {
                // An unterminated tag: the rest is text, scanned once.
                i = b.len();
                continue;
            };
            flush_text!(i);
            i += end;
            text_start = i;
            if SKIP.contains(&tag.as_str()) && !self_close {
                i = find_close_tag(html, i, &tag).unwrap_or(html.len());
                i += html[i..].find('>').map_or(html.len() - i, |e| e + 1);
                text_start = i;
                continue;
            }
            implied_close(&mut stack, &tag);
            let void = self_close || VOID.contains(&tag.as_str());
            let el = Element {
                tag,
                attrs,
                children: Vec::new(),
            };
            if void {
                top(&mut stack).children.push(Node::Element(el));
            } else if stack.len() < MAX_DEPTH {
                stack.push(el);
            }
        } else {
            i += 1;
        }
    }
    flush_text!(b.len());
    while stack.len() > 1 {
        pop(&mut stack);
    }
    stack.pop().map(|r| r.children).unwrap_or_default()
}

/// Longest end tag name taken as one (real names are far shorter).
const MAX_TAG_NAME: usize = 32;

/// Position of the next `>` at or after `from`, cached across calls.
fn next_gt(html: &str, from: usize, cache: &mut Option<Option<usize>>) -> Option<usize> {
    match *cache {
        Some(None) => None,
        Some(Some(p)) if p >= from => Some(p),
        _ => {
            let found = html[from..].find('>').map(|e| e + from);
            *cache = Some(found);
            found
        }
    }
}

/// Position of the next `</tag` (any case) at or after `from`, without
/// copying the text.
fn find_close_tag(html: &str, from: usize, tag: &str) -> Option<usize> {
    let b = html.as_bytes();
    let t = tag.as_bytes();
    let mut i = from;
    while let Some(at) = b[i..].iter().position(|&c| c == b'<') {
        let p = i + at;
        if b.get(p + 1) == Some(&b'/')
            && b.len() >= p + 2 + t.len()
            && b[p + 2..p + 2 + t.len()].eq_ignore_ascii_case(t)
        {
            return Some(p);
        }
        i = p + 1;
    }
    None
}

fn top(stack: &mut [Element]) -> &mut Element {
    let last = stack.len() - 1;
    &mut stack[last]
}

fn pop(stack: &mut Vec<Element>) {
    if stack.len() > 1
        && let Some(el) = stack.pop()
    {
        top(stack).children.push(Node::Element(el));
    }
}

fn push_text(stack: &mut [Element], t: String) {
    if t.is_empty() {
        return;
    }
    let ch = &mut top(stack).children;
    if let Some(Node::Text(prev)) = ch.last_mut() {
        prev.push_str(&t);
    } else {
        ch.push(Node::Text(t));
    }
}

fn close(stack: &mut Vec<Element>, name: &str) {
    let Some(at) = stack.iter().rposition(|e| e.tag == name) else {
        return;
    };
    if at == 0 {
        return;
    }
    while stack.len() > at {
        pop(stack);
    }
}

/// The few end tags HTML lets authors leave out.
fn implied_close(stack: &mut Vec<Element>, new: &str) {
    loop {
        let t = stack.last().map(|e| e.tag.as_str()).unwrap_or("");
        let closes = match t {
            "li" => new == "li",
            "p" => new == "p" || BLOCKISH.contains(&new),
            "td" | "th" => matches!(new, "td" | "th" | "tr"),
            "tr" => new == "tr",
            _ => false,
        };
        if !closes || stack.len() < 2 {
            return;
        }
        pop(stack);
    }
}

/// An opening tag: length consumed, name, attributes, self-closing.
type OpenTag = (usize, String, Vec<(String, String)>, bool);

/// Parses `<name attrs...>`.
fn open_tag(s: &str) -> Option<OpenTag> {
    let b = s.as_bytes();
    let mut i = 1;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b':') {
        i += 1;
    }
    let tag = s[1..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_close = false;
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
        match b[i] {
            b'>' => {
                i += 1;
                break;
            }
            b'/' => {
                self_close = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        self_close = false;
        let ns = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == ns {
            i += 1;
            continue;
        }
        let name = s[ns..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                let ve = b[vs..].iter().position(|&c| c == q)? + vs;
                value = decode(&s[vs..ve]);
                i = ve + 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = decode(&s[vs..i]);
            }
        }
        attrs.push((name, value));
    }
    Some((i, tag, attrs, self_close))
}

fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Names are short: look only a few bytes ahead.
        let end = rest.as_bytes()[..rest.len().min(11)]
            .iter()
            .position(|&c| c == b';');
        let decoded = end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e)));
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

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let n = match num.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(n).filter(|&c| c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "hellip" => '\u{2026}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        "middot" => '\u{b7}',
        "trade" => '\u{2122}',
        "laquo" => '\u{ab}',
        "raquo" => '\u{bb}',
        "euro" => '\u{20ac}',
        "deg" => '\u{b0}',
        "times" => '\u{d7}',
        _ => return None,
    })
}

// ---- walker ----

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// An element that starts its own block.
fn is_block(e: &Element) -> bool {
    matches!(
        e.tag.as_str(),
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "pre"
            | "hr"
            | "table"
            | "section"
            | "article"
            | "body"
            | "html"
            | "header"
            | "footer"
            | "figure"
            | "figcaption"
            | "main"
            | "img"
    )
}

fn has_block(e: &Element, depth: usize) -> bool {
    depth < MAX_DEPTH
        && e.children.iter().any(|n| match n {
            Node::Element(c) => is_block(c) || has_block(c, depth + 1),
            Node::Text(_) => false,
        })
}

fn blocks_of(nodes: &[Node], depth: usize, out: &mut Vec<Block>) {
    if depth > MAX_DEPTH {
        return;
    }
    let mut run: Vec<Inline> = Vec::new();
    for n in nodes {
        match n {
            Node::Text(t) => push_inline_text(&mut run, t, Style::default()),
            Node::Element(e) => {
                if is_block(e) || (has_block(e, 0) && !is_inline_known(e)) {
                    flush_paragraph(&mut run, out);
                    block(e, depth, out);
                } else {
                    inline(e, Style::default(), &mut run, depth);
                }
            }
        }
    }
    flush_paragraph(&mut run, out);
}

fn flush_paragraph(run: &mut Vec<Inline>, out: &mut Vec<Block>) {
    let inl = finish(std::mem::take(run));
    if !inl.is_empty() {
        out.push(Block::Paragraph(inl));
    }
}

fn block(e: &Element, depth: usize, out: &mut Vec<Block>) {
    match e.tag.as_str() {
        "p" => {
            let inl = inlines_of(&e.children, depth + 1);
            // An image inside a paragraph is its own block, before the text.
            collect_images(&e.children, out, 0);
            if !inl.is_empty() {
                out.push(Block::Paragraph(inl));
            }
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let inl = inlines_of(&e.children, depth + 1);
            if !inl.is_empty() {
                out.push(Block::Heading(inl));
            }
        }
        "ul" | "ol" => list(e, 0, depth, out),
        "li" => {
            // A stray item outside a list.
            let inl = inlines_of(&e.children, depth + 1);
            if !inl.is_empty() {
                out.push(Block::List {
                    style: ListStyle::Bullet,
                    indent: 0,
                    items: vec![inl],
                });
            }
        }
        "blockquote" => {
            let mut inner = Vec::new();
            blocks_of(&e.children, depth + 1, &mut inner);
            if !inner.is_empty() {
                out.push(Block::Quote(inner));
            }
        }
        "pre" => {
            let mut text = String::new();
            raw_text(&e.children, &mut text, 0);
            let text = text.trim_end_matches('\n').to_string();
            if !text.is_empty() {
                out.push(Block::Code {
                    lang: find_lang(&e.children),
                    text: text.into(),
                    links: Default::default(),
                });
            }
        }
        "hr" => out.push(Block::Divider),
        "img" => {
            if let Some(b) = image(e) {
                out.push(b);
            }
        }
        "table" => {
            if let Some(b) = table(e, depth) {
                out.push(b);
            }
        }
        _ => blocks_of(&e.children, depth + 1, out),
    }
}

fn collect_images(nodes: &[Node], out: &mut Vec<Block>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for n in nodes {
        if let Node::Element(e) = n {
            if e.tag == "img" {
                if let Some(b) = image(e) {
                    out.push(b);
                }
            } else {
                collect_images(&e.children, out, depth + 1);
            }
        }
    }
}

fn image(e: &Element) -> Option<Block> {
    let src = e.attr("src")?.trim();
    if !(src.starts_with("https://") || src.starts_with("http://")) {
        return None;
    }
    let source = if host_of(src) == Some("files.slack.com") {
        ImageRef::Provider(RemoteUrl(src.into()))
    } else {
        ImageRef::Web(src.into())
    };
    Some(Block::Image {
        source,
        alt: e.attr("alt").unwrap_or("").into(),
        title: e.attr("title").filter(|t| !t.is_empty()).map(Into::into),
    })
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    Some(host.rsplit_once('@').map_or(host, |(_, h)| h))
}

fn find_lang(nodes: &[Node]) -> Option<Arc<str>> {
    for n in nodes {
        if let Node::Element(e) = n
            && e.tag == "code"
            && let Some(c) = e.attr("class")
        {
            for tok in c.split_ascii_whitespace() {
                if let Some(l) = tok
                    .strip_prefix("language-")
                    .or_else(|| tok.strip_prefix("lang-"))
                    && !l.is_empty()
                {
                    return Some(l.into());
                }
            }
        }
    }
    None
}

fn raw_text(nodes: &[Node], out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) if e.tag == "br" => out.push('\n'),
            Node::Element(e) => raw_text(&e.children, out, depth + 1),
        }
    }
}

// ---- lists ----

fn is_checked_token(t: &str) -> bool {
    t == "checked" || t.ends_with("-checked") || t.ends_with("_checked")
}

fn is_unchecked_token(t: &str) -> bool {
    t == "unchecked" || t.ends_with("-unchecked") || t.ends_with("_unchecked")
}

/// A checkbox input in an item, outside its nested lists: whether it is on.
fn checkbox_state(nodes: &[Node], depth: usize) -> Option<bool> {
    if depth > 8 {
        return None;
    }
    for n in nodes {
        if let Node::Element(e) = n {
            if e.tag == "ul" || e.tag == "ol" {
                continue;
            }
            if e.tag == "input" && e.attr("type") == Some("checkbox") {
                return Some(e.attr("checked").is_some());
            }
            if let Some(v) = checkbox_state(&e.children, depth + 1) {
                return Some(v);
            }
        }
    }
    None
}

fn list(e: &Element, indent: u8, depth: usize, out: &mut Vec<Block>) {
    if depth > MAX_DEPTH {
        return;
    }
    let ordered = e.tag == "ol";
    let checklist = e.has_class(|t| t.contains("checklist"));
    let mut number: u32 = e
        .attr("start")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(1);
    // Items since the last nested list, flushed as one list.
    let mut pending: Vec<Vec<Inline>> = Vec::new();
    let mut pending_start = number;
    let flush = |pending: &mut Vec<Vec<Inline>>, start: u32, out: &mut Vec<Block>| {
        if pending.is_empty() {
            return;
        }
        out.push(Block::List {
            style: if ordered {
                ListStyle::Ordered { start }
            } else {
                ListStyle::Bullet
            },
            indent,
            items: std::mem::take(pending),
        });
    };
    for n in &e.children {
        let Node::Element(li) = n else { continue };
        if li.tag == "ul" || li.tag == "ol" {
            flush(&mut pending, pending_start, out);
            list(li, indent.saturating_add(1), depth + 1, out);
            pending_start = number;
            continue;
        }
        if li.tag != "li" {
            continue;
        }
        let check = if li.has_class(is_checked_token) {
            Some(true)
        } else if li.has_class(is_unchecked_token) {
            Some(false)
        } else if let Some(c) = checkbox_state(&li.children, 0) {
            Some(c)
        } else if checklist {
            Some(false)
        } else {
            None
        };
        let mut own = Vec::new();
        let mut nested = Vec::new();
        for c in &li.children {
            match c {
                Node::Element(ce) if ce.tag == "ul" || ce.tag == "ol" => nested.push(ce),
                other => own.push(other),
            }
        }
        let mut run = Vec::new();
        for c in own {
            inline_node(c, Style::default(), &mut run, depth + 1);
        }
        let inl = finish(run);
        match check {
            Some(checked) => {
                flush(&mut pending, pending_start, out);
                out.push(Block::List {
                    style: ListStyle::Check { checked },
                    indent,
                    items: vec![inl],
                });
            }
            None => {
                if pending.is_empty() {
                    pending_start = number;
                }
                pending.push(inl);
            }
        }
        number = number.saturating_add(1);
        for ne in nested {
            flush(&mut pending, pending_start, out);
            list(ne, indent.saturating_add(1), depth + 1, out);
            pending_start = number;
        }
    }
    flush(&mut pending, pending_start, out);
}

// ---- tables ----

fn table(e: &Element, depth: usize) -> Option<Block> {
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
    let mut header = false;
    collect_rows(e, &mut rows, &mut header, depth, 0);
    (!rows.is_empty()).then_some(Block::Table {
        header,
        rows,
        controls: Vec::new(),
    })
}

fn collect_rows(
    e: &Element,
    rows: &mut Vec<Vec<Vec<Inline>>>,
    header: &mut bool,
    depth: usize,
    d: usize,
) {
    if d > 8 {
        return;
    }
    for n in &e.children {
        let Node::Element(c) = n else { continue };
        match c.tag.as_str() {
            "tr" => {
                let mut cells = Vec::new();
                let mut th = false;
                for cell in &c.children {
                    if let Node::Element(ce) = cell
                        && (ce.tag == "td" || ce.tag == "th")
                    {
                        th |= ce.tag == "th";
                        cells.push(inlines_of(&ce.children, depth + 1));
                    }
                }
                if rows.is_empty() && th {
                    *header = true;
                }
                rows.push(cells);
            }
            "thead" | "tbody" | "tfoot" => collect_rows(c, rows, header, depth, d + 1),
            _ => {}
        }
    }
}

// ---- inlines ----

fn is_inline_known(e: &Element) -> bool {
    matches!(
        e.tag.as_str(),
        "a" | "b"
            | "strong"
            | "i"
            | "em"
            | "s"
            | "del"
            | "strike"
            | "u"
            | "ins"
            | "code"
            | "kbd"
            | "samp"
            | "tt"
            | "br"
            | "span"
            | "sup"
            | "sub"
            | "mark"
            | "small"
            | "control"
            | "font"
            | "abbr"
            | "time"
    )
}

fn inlines_of(nodes: &[Node], depth: usize) -> Vec<Inline> {
    let mut run = Vec::new();
    for n in nodes {
        inline_node(n, Style::default(), &mut run, depth);
    }
    finish(run)
}

fn inline_node(n: &Node, style: Style, run: &mut Vec<Inline>, depth: usize) {
    match n {
        Node::Text(t) => push_inline_text(run, t, style),
        Node::Element(e) => inline(e, style, run, depth),
    }
}

fn mention_of(e: &Element) -> Option<Inline> {
    let id = e.attr("data-remote-id")?.trim();
    let label = clean_label(&text_of(&e.children));
    match id.chars().next()? {
        'U' | 'W' => Some(Inline::User {
            id: UserId(id.into()),
            label,
        }),
        'C' | 'G' => Some(Inline::Conversation {
            id: ConversationId(id.into()),
            label,
        }),
        _ => None,
    }
}

/// Collapsed text without its `@` or `#` prefix, `None` when empty.
fn clean_label(s: &str) -> Option<Arc<str>> {
    let t = collapse(s);
    let t = t.trim().trim_start_matches(['@', '#']).trim();
    (!t.is_empty()).then(|| t.into())
}

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if is_ws(c) {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out
}

fn text_of(nodes: &[Node]) -> String {
    let mut s = String::new();
    raw_text(nodes, &mut s, 0);
    s
}

/// `/team/U...` (user) or `/archives/C...` (conversation) on a `*.slack.com` link.
fn mention_link(href: &str, label: Option<Arc<str>>) -> Option<Inline> {
    let host = host_of(href)?;
    if !(host == "slack.com" || host.ends_with(".slack.com")) {
        return None;
    }
    let after = &href[href.find("://")? + 3..];
    let path = &after[after.find('/')?..];
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut segs = path.split('/').filter(|s| !s.is_empty());
    let kind = segs.next()?;
    let id = segs.next()?;
    if segs.next().is_some() {
        // A message permalink or deeper path stays a plain link.
        return None;
    }
    if id.len() < 2
        || !id
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return None;
    }
    match (kind, id.chars().next()?) {
        ("team", 'U' | 'W') => Some(Inline::User {
            id: UserId(id.into()),
            label,
        }),
        ("archives", 'C' | 'G') => Some(Inline::Conversation {
            id: ConversationId(id.into()),
            label,
        }),
        _ => None,
    }
}

fn inline(e: &Element, style: Style, run: &mut Vec<Inline>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if let Some(m) = mention_of(e) {
        run.push(m);
        return;
    }
    let mut s = style;
    match e.tag.as_str() {
        "br" => {
            run.push(Inline::LineBreak);
            return;
        }
        "input" | "img" | "hr" => return,
        "b" | "strong" => s.bold = true,
        "i" | "em" => s.italic = true,
        "s" | "del" | "strike" => s.strike = true,
        "u" | "ins" => s.underline = true,
        "code" | "kbd" | "samp" | "tt" => {
            let t = collapse(&text_of(&e.children));
            let t = t.trim_matches(' ');
            if !t.is_empty() {
                run.push(Inline::Code(t.into()));
            }
            return;
        }
        "a" => {
            let href = e.attr("href").map(str::trim).unwrap_or("");
            let text = collapse(&text_of(&e.children));
            let text = text.trim();
            let label = (!text.is_empty()).then(|| Arc::<str>::from(text));
            if let Some(m) = mention_link(href, label.as_deref().and_then(clean_label)) {
                run.push(m);
                return;
            }
            let lower = href.to_ascii_lowercase();
            if ["https://", "http://", "mailto:"]
                .iter()
                .any(|p| lower.starts_with(p))
            {
                run.push(Inline::Link {
                    url: href.into(),
                    label: label.filter(|l| &**l != href),
                    style: s,
                });
                return;
            }
        }
        // Block tags met inside inline content (an item holding paragraphs):
        // their text joins the line, a space apart.
        t if BLOCKISH.contains(&t) || t == "p" || t == "li" => {
            push_inline_text(run, " ", s);
            for c in &e.children {
                inline_node(c, s, run, depth + 1);
            }
            push_inline_text(run, " ", s);
            return;
        }
        _ => {}
    }
    for c in &e.children {
        inline_node(c, s, run, depth + 1);
    }
}

/// Adds text with HTML whitespace collapsing across node borders.
fn push_inline_text(run: &mut Vec<Inline>, text: &str, style: Style) {
    let mut t = collapse(text);
    let at_start = match run.last() {
        None | Some(Inline::LineBreak) => true,
        Some(Inline::Text { text, .. }) => text.ends_with(' '),
        _ => false,
    };
    if at_start && t.starts_with(' ') {
        t.remove(0);
    }
    if t.is_empty() {
        return;
    }
    run.push(Inline::Text {
        text: t.into(),
        style,
    });
}

/// Merges adjacent same-style text (one pass, each string built once), trims
/// the ends and drops empty text; a run of only line breaks is empty.
fn finish(run: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(run.len());
    let mut acc: Option<(String, Style)> = None;
    fn flush(acc: &mut Option<(String, Style)>, out: &mut Vec<Inline>) {
        if let Some((text, style)) = acc.take() {
            out.push(Inline::Text {
                text: text.into(),
                style,
            });
        }
    }
    for i in run {
        match i {
            Inline::Text { text, style } => match &mut acc {
                Some((buf, s)) if *s == style => buf.push_str(&text),
                _ => {
                    flush(&mut acc, &mut out);
                    acc = Some((text.to_string(), style));
                }
            },
            other => {
                flush(&mut acc, &mut out);
                out.push(other);
            }
        }
    }
    flush(&mut acc, &mut out);
    let lead = out
        .iter()
        .take_while(|i| matches!(i, Inline::LineBreak))
        .count();
    out.drain(..lead);
    while matches!(out.last(), Some(Inline::LineBreak)) {
        out.pop();
    }
    if let Some(Inline::Text { text, .. }) = out.first_mut() {
        *text = text.trim_start_matches(' ').into();
    }
    if let Some(Inline::Text { text, .. }) = out.last_mut() {
        *text = text.trim_end_matches(' ').into();
    }
    out.retain(|i| !matches!(i, Inline::Text { text, .. } if text.is_empty()));
    out
}
