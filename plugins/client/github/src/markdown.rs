//! GitHub-flavoured markdown as view nodes: what a pull request
//! description, a comment or a review says, drawn with the host's own
//! toolkit instead of as raw text.
//!
//! [`render`] reads the text with `pulldown-cmark` and writes nodes within
//! [`Limits`], counted by the tree size rule (16 bytes a node, every string,
//! 4 a list element). What does not fit is left out and a "Show on GitHub"
//! link is added.
//!
//! - Headings: `#` and `##` are `heading` nodes, deeper ones `label` nodes.
//!   Both are plain text.
//! - Paragraphs are `text` nodes with bold, italic, code and link spans. A
//!   line break in the source is a line break, as GitHub draws comments.
//! - A list, with its nested lists, is one `text` node: a line per item
//!   with a marker (`•`, `◦`, `1.`, and for a task `□` or, when done, `✓`)
//!   and no-break spaces as indent. The app's own font has those two task
//!   marks; it has no ballot boxes (`☐`, `☑`), which drew as blanks.
//! - Fenced and indented code are `code` nodes with the fence's language.
//! - A block quote is a `card` around its content; a GitHub alert
//!   (`> [!NOTE]`) is a `callout` with plain text.
//! - A small table is a `table` node (the host wraps its cells). Any other
//!   table is a `text` node per row, a line per cell with the column name
//!   in bold.
//! - `---` is a `divider`. Images are their alt text. HTML comments are
//!   dropped and other HTML is shown as text without its tags.
//!
//! A link span opens in the browser when clicked, so only `https` links on
//! github.com and gist.github.com are link spans ([`opens`]). Any other
//! link is plain text followed by its address in parentheses.

use std::mem;

use parla_client_plugin_sdk::view::{
    Builder, Span, Tone, callout, card, code, divider, heading, label, rich, span, table,
};
use pulldown_cmark::{
    BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use crate::strings;

/// The marks of a task list item, with the space after them. Both are
/// glyphs of the app's bundled interface font, so they draw on every
/// platform without a fallback font.
const TASK_OPEN: &str = "\u{25a1} ";
const TASK_DONE: &str = "\u{2713} ";

/// How much of a view tree one rendered text may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub nodes: usize,
    pub bytes: usize,
}

/// The tree size rule: bytes of a node and of a list element.
const NODE: usize = 16;
const ELEMENT: usize = 4;
const ELLIPSIS: &str = "\u{2026}";
const NBSP: &str = "\u{a0}";

const MAX_INPUT_BYTES: usize = 256 * 1024;
const MAX_CODE_LINES: usize = crate::cards::MAX_CODE_LINES;
const MAX_HEADING_BYTES: usize = 300;
const MAX_ALERT_BYTES: usize = 2_000;
const MAX_ALT_BYTES: usize = 200;
const MAX_URL_BYTES: usize = 2_000;
const MAX_LANGUAGE_BYTES: usize = 32;
/// Block quotes inside block quotes drawn as cards; deeper ones are flat.
const MAX_QUOTE_DEPTH: usize = 2;
/// The largest table drawn as a `table` node.
const TABLE_COLUMNS: usize = 4;
const TABLE_ROWS: usize = 30;
const TABLE_CELL_CHARS: usize = 24;
/// Most rows of any table.
const MAX_TABLE_ROWS: usize = 100;

/// True for a link the app opens for this plugin: `https` on github.com or
/// gist.github.com.
pub fn opens(url: &str) -> bool {
    if url.len() > MAX_URL_BYTES || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    ["https://github.com", "https://gist.github.com"]
        .iter()
        .any(|origin| {
            url.get(..origin.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(origin))
                && matches!(
                    url.as_bytes().get(origin.len()),
                    None | Some(b'/' | b'?' | b'#')
                )
        })
}

/// True for an address worth showing next to a link that is not a span.
fn shows(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    url.len() <= MAX_URL_BYTES
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && ["https://", "http://", "mailto:"]
            .iter()
            .any(|scheme| lower.starts_with(scheme))
}

/// `markdown` as nodes within `limits`. `url` is where the whole text can
/// be read: the target of the link added when something was left out.
pub fn render(markdown: &str, limits: Limits, url: &str) -> Vec<Builder> {
    let notice = if opens(url) {
        strings::t("show-on-github").len() + url.len()
    } else {
        strings::t("text-cut").len()
    };
    let reserve = NODE + ELEMENT + notice;
    if limits.nodes == 0 || limits.bytes < reserve {
        return Vec::new();
    }
    let mut writer = Writer::new(limits.nodes - 1, limits.bytes - reserve);

    let normalised;
    let mut source = markdown;
    if source.contains('\r') {
        normalised = source.replace("\r\n", "\n").replace('\r', "\n");
        source = &normalised;
    }
    let max_input = limits.bytes.saturating_mul(4).clamp(4_096, MAX_INPUT_BYTES);
    if source.len() > max_input {
        let end = source.floor_char_boundary(max_input);
        // At the end of a line, when one is near.
        let end = match source[..end].rfind('\n') {
            Some(line) if end - line <= 1_024 => line,
            _ => end,
        };
        source = &source[..end];
        writer.cut = true;
    }

    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_GFM;
    for event in Parser::new_ext(source, options) {
        if writer.full {
            break;
        }
        writer.event(event);
    }
    let cut = writer.cut;
    let mut nodes = writer.finish();
    if cut {
        nodes.push(if opens(url) {
            rich([Span {
                link: Some(url.to_string()),
                ..span(strings::t("show-on-github"))
            }])
        } else {
            rich([span(strings::t("text-cut"))])
        });
    }
    nodes
}

/// A finished block, before it is charged and built.
enum Block {
    Text(Vec<Span>),
    Heading(String),
    Label(String),
    Code {
        text: String,
        language: Option<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Divider,
    Callout {
        tone: Tone,
        title: String,
        text: String,
    },
}

impl Block {
    /// The bytes of the node's strings and list elements.
    fn cost(&self) -> usize {
        match self {
            Block::Text(spans) => spans.iter().map(span_cost).sum(),
            Block::Heading(text) | Block::Label(text) => text.len(),
            Block::Code { text, language } => text.len() + language.as_ref().map_or(0, String::len),
            Block::Table { columns, rows } => {
                columns.iter().map(|c| ELEMENT + c.len()).sum::<usize>()
                    + rows
                        .iter()
                        .map(|row| ELEMENT + row.iter().map(|c| ELEMENT + c.len()).sum::<usize>())
                        .sum::<usize>()
            }
            Block::Divider => 0,
            Block::Callout { title, text, .. } => title.len() + text.len(),
        }
    }

    /// The block as plain text, for a callout.
    fn plain(&self) -> String {
        match self {
            Block::Text(spans) => plain(spans),
            Block::Heading(text) | Block::Label(text) => text.clone(),
            Block::Code { text, .. } => text.clone(),
            Block::Table { columns, rows } => std::iter::once(columns)
                .chain(rows)
                .map(|row| row.join(" | "))
                .collect::<Vec<_>>()
                .join("\n"),
            Block::Divider => String::new(),
            Block::Callout { text, .. } => text.clone(),
        }
    }

    fn build(self) -> Builder {
        match self {
            Block::Text(spans) => rich(spans),
            Block::Heading(text) => heading(text),
            Block::Label(text) => label(text),
            Block::Code { text, language } => code(text, language.as_deref()),
            Block::Table { columns, rows } => table(columns, rows).into(),
            Block::Divider => divider(),
            Block::Callout { tone, title, text } => callout(tone, text).title(title).into(),
        }
    }
}

fn span_cost(span: &Span) -> usize {
    ELEMENT + span.text.len() + span.link.as_ref().map_or(0, String::len)
}

fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

fn push_capped(out: &mut String, text: &str, max: usize) {
    let room = max.saturating_sub(out.len());
    out.push_str(&text[..text.floor_char_boundary(room)]);
}

struct Link {
    url: String,
    /// Drawn as a link span.
    clickable: bool,
    /// The link's own text, to tell when it already is the address.
    text: String,
}

struct CodeText {
    language: Option<String>,
    text: String,
    lines: usize,
    cut: bool,
}

#[derive(Default)]
struct TableText {
    head: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    row: Vec<Vec<Span>>,
}

struct ListState {
    /// The next number of an ordered list.
    next: Option<u64>,
    /// The open item already has a paragraph.
    content: bool,
}

/// What starts the next line of a list.
struct Prefix {
    indent: String,
    marker: String,
}

enum Quote {
    Card,
    Alert,
    Flat,
}

struct Alert {
    tone: Tone,
    title: String,
    text: String,
    full: bool,
}

struct Writer {
    nodes: usize,
    bytes: usize,
    /// Nothing more fits: stop reading.
    full: bool,
    /// Something was left out: add the link to the whole text.
    cut: bool,
    /// The root's nodes, then those of each open card.
    stack: Vec<Vec<Builder>>,
    /// Open block quotes, each with the lists it interrupted.
    quotes: Vec<(Quote, Vec<ListState>)>,
    alert: Option<Alert>,
    /// The open paragraph, list or table cell.
    spans: Vec<Span>,
    /// Bytes gathered for the open block, and for the open table's
    /// finished cells: not charged until the block is pushed.
    pending: usize,
    held: usize,
    bold: u32,
    italic: u32,
    link: Option<Link>,
    /// The open image's address and alt text.
    image: Option<(String, String)>,
    heading: Option<(HeadingLevel, String)>,
    code: Option<CodeText>,
    table: Option<TableText>,
    html: Option<String>,
    lists: Vec<ListState>,
    prefix: Option<Prefix>,
}

impl Writer {
    fn new(nodes: usize, bytes: usize) -> Self {
        Self {
            nodes,
            bytes,
            full: false,
            cut: false,
            stack: vec![Vec::new()],
            quotes: Vec::new(),
            alert: None,
            spans: Vec::new(),
            pending: 0,
            held: 0,
            bold: 0,
            italic: 0,
            link: None,
            image: None,
            heading: None,
            code: None,
            table: None,
            html: None,
            lists: Vec::new(),
            prefix: None,
        }
    }

    fn stop(&mut self) {
        self.full = true;
        self.cut = true;
    }

    /// Bytes the open block may still gather.
    fn room(&self) -> usize {
        let alert = self
            .alert
            .as_ref()
            .map_or(0, |a| a.title.len() + a.text.len() + ELLIPSIS.len());
        self.bytes
            .saturating_sub(NODE + ELLIPSIS.len() + self.pending + self.held + alert)
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if self.code.is_some() {
                    self.code_text(&text);
                } else if let Some(html) = &mut self.html {
                    html.push_str(&text);
                } else {
                    self.text(&text);
                }
            }
            Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                self.inline(&text, true)
            }
            Event::Html(text) => match &mut self.html {
                Some(html) => html.push_str(&text),
                None => self.inline_html(&text),
            },
            Event::InlineHtml(text) => self.inline_html(&text),
            Event::FootnoteReference(name) => self.inline(&format!("[{name}]"), false),
            Event::SoftBreak | Event::HardBreak => self.line_break(),
            Event::Rule => {
                self.flush_text();
                self.push_block(Block::Divider);
            }
            Event::TaskListMarker(done) => {
                let marker = if done { TASK_DONE } else { TASK_OPEN };
                match &mut self.prefix {
                    Some(prefix) => prefix.marker = marker.to_string(),
                    None => self.inline(marker, false),
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if self.prefix.is_none()
                    && let Some(list) = self.lists.last()
                    && list.content
                {
                    self.prefix = Some(Prefix {
                        indent: self.continuation(),
                        marker: String::new(),
                    });
                }
            }
            Tag::Heading { level, .. } => {
                self.flush_text();
                self.heading = Some((level, String::new()));
            }
            Tag::BlockQuote(kind) => self.open_quote(kind),
            Tag::CodeBlock(kind) => {
                self.flush_text();
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '{'))
                        .next()
                        .map(str::to_ascii_lowercase)
                        .filter(|name| !name.is_empty() && name.len() <= MAX_LANGUAGE_BYTES),
                    CodeBlockKind::Indented => None,
                };
                self.pending = language.as_ref().map_or(0, String::len);
                self.code = Some(CodeText {
                    language,
                    text: String::new(),
                    lines: 0,
                    cut: false,
                });
            }
            Tag::HtmlBlock => {
                self.flush_text();
                self.html = Some(String::new());
            }
            Tag::List(first) => {
                if self.lists.is_empty() {
                    self.flush_text();
                }
                self.lists.push(ListState {
                    next: first,
                    content: false,
                });
            }
            Tag::Item => {
                // An item with nothing before its nested list keeps its marker.
                self.write_prefix();
                let depth = self.lists.len().max(1);
                let marker = match self.lists.last_mut() {
                    Some(list) => {
                        list.content = false;
                        match &mut list.next {
                            Some(number) => {
                                let marker = format!("{number}. ");
                                *number += 1;
                                marker
                            }
                            None if depth == 1 => "\u{2022} ".to_string(),
                            None => "\u{25e6} ".to_string(),
                        }
                    }
                    None => String::new(),
                };
                self.prefix = Some(Prefix {
                    indent: NBSP.repeat(4 * (depth - 1)),
                    marker,
                });
            }
            Tag::Table(_) => {
                self.flush_text();
                self.table = Some(TableText::default());
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Link { dest_url, .. } if self.link.is_none() => {
                let clickable = opens(&dest_url)
                    && self.alert.is_none()
                    && self.heading.is_none()
                    && self.image.is_none();
                self.link = Some(Link {
                    url: dest_url.to_string(),
                    clickable,
                    text: String::new(),
                });
            }
            // An image inside an alt text adds to that text.
            Tag::Image { dest_url, .. } if self.image.is_none() => {
                self.image = Some((dest_url.to_string(), String::new()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => match self.lists.last_mut() {
                Some(list) => list.content = true,
                None => self.flush_text(),
            },
            TagEnd::Heading(_) => self.end_heading(),
            TagEnd::BlockQuote(_) => self.close_quote(),
            TagEnd::CodeBlock => self.end_code(),
            TagEnd::HtmlBlock => self.end_html(),
            TagEnd::List(_) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.flush_text();
                }
            }
            TagEnd::Item => {
                // An empty item still shows its marker.
                if self.prefix.as_ref().is_some_and(|p| !p.marker.is_empty()) {
                    self.write_prefix();
                }
                self.prefix = None;
            }
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.head = mem::take(&mut table.row);
                }
            }
            TagEnd::TableRow => self.end_row(),
            TagEnd::TableCell => self.end_cell(),
            TagEnd::Table => self.end_table(),
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Link => self.end_link(),
            TagEnd::Image => self.end_image(),
            _ => {}
        }
    }

    // Inline text.

    /// The indent of a list item's second and later lines.
    fn continuation(&self) -> String {
        NBSP.repeat(4 * self.lists.len().saturating_sub(1) + 3)
    }

    fn write_prefix(&mut self) {
        let Some(prefix) = self.prefix.take() else {
            return;
        };
        let mut line = String::new();
        if !self.spans.is_empty() {
            line.push('\n');
        }
        line.push_str(&prefix.indent);
        line.push_str(&prefix.marker);
        self.push_span(&line, false, false, false, None);
    }

    /// Text in the current style, to wherever inline text goes now.
    fn inline(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        if let Some((_, alt)) = &mut self.image {
            push_capped(alt, text, MAX_ALT_BYTES);
            return;
        }
        if let Some((_, title)) = &mut self.heading {
            push_capped(title, text, MAX_HEADING_BYTES);
            return;
        }
        self.write_prefix();
        let url = match &mut self.link {
            Some(link) => {
                push_capped(&mut link.text, text, MAX_URL_BYTES);
                link.clickable.then(|| link.url.clone())
            }
            None => None,
        };
        self.push_span(text, self.bold > 0, self.italic > 0, code, url.as_deref());
    }

    /// Text that may hold bare links: those the app opens become link spans.
    fn text(&mut self, text: &str) {
        if self.link.is_some() || self.image.is_some() || self.heading.is_some() {
            self.inline(text, false);
            return;
        }
        const SCHEME: &str = "https://";
        let mut rest = text;
        while let Some(at) = rest.find(SCHEME) {
            let tail = &rest[at..];
            let end = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
                .unwrap_or(tail.len());
            let url = tail[..end]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '*', '_']);
            // An address of its own, not the tail of another one or of a word.
            let apart = rest[..at].chars().next_back().is_none_or(|c| {
                c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '*' | '_')
            });
            if apart && opens(url) && self.alert.is_none() {
                self.inline(&rest[..at], false);
                self.write_prefix();
                self.push_span(url, self.bold > 0, self.italic > 0, false, Some(url));
                rest = &tail[url.len()..];
            } else {
                self.inline(&rest[..at + end], false);
                rest = &tail[end..];
            }
        }
        self.inline(rest, false);
    }

    fn inline_html(&mut self, html: &str) {
        let text = strip_tags(html);
        if text == "\n" {
            self.line_break();
        } else {
            self.inline(&text, false);
        }
    }

    fn line_break(&mut self) {
        if self.image.is_some() || self.heading.is_some() || self.table.is_some() {
            self.inline(" ", false);
        } else if !self.spans.is_empty() {
            let mut line = String::from("\n");
            if !self.lists.is_empty() {
                line.push_str(&self.continuation());
            }
            self.push_span(&line, false, false, false, None);
        }
    }

    /// Appends to the open block as far as the budget goes.
    fn push_span(&mut self, text: &str, bold: bool, italic: bool, code: bool, link: Option<&str>) {
        if text.is_empty() || self.full {
            return;
        }
        let merge = self.spans.last().is_some_and(|s| {
            s.bold == bold && s.italic == italic && s.code == code && s.link.as_deref() == link
        });
        let overhead = if merge {
            0
        } else {
            ELEMENT + link.map_or(0, str::len)
        };
        let room = self.room();
        let fit = text.floor_char_boundary(room.saturating_sub(overhead));
        if fit == 0 {
            self.stop();
            return;
        }
        match self.spans.last_mut() {
            Some(last) if merge => last.text.push_str(&text[..fit]),
            _ => self.spans.push(Span {
                text: text[..fit].to_string(),
                bold,
                italic,
                code,
                link: link.map(Into::into),
            }),
        }
        self.pending += overhead + fit;
        if fit < text.len() {
            if let Some(last) = self.spans.last_mut() {
                last.text.push_str(ELLIPSIS);
                self.pending += ELLIPSIS.len();
            }
            self.stop();
        }
    }

    fn end_link(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        if link.clickable {
            if link.text.is_empty() {
                self.write_prefix();
                self.push_span(
                    &link.url,
                    self.bold > 0,
                    self.italic > 0,
                    false,
                    Some(&link.url),
                );
            }
            return;
        }
        if self.heading.is_some() || !shows(&link.url) {
            return;
        }
        // Not a span: the address follows the text, so it can be read and
        // copied but never looks clickable.
        let address = link.url.strip_prefix("mailto:").unwrap_or(&link.url);
        let shown = link.text.trim();
        if shown.is_empty() {
            self.inline(address, false);
        } else if shown != link.url && shown != address {
            self.inline(&format!(" ({address})"), false);
        }
    }

    fn end_image(&mut self) {
        let Some((src, alt)) = self.image.take() else {
            return;
        };
        let name = match alt.trim() {
            "" => strings::t("image"),
            alt => alt.to_string(),
        };
        if self.link.is_some() || self.heading.is_some() {
            self.inline(&name, false);
        } else if opens(&src) && self.alert.is_none() {
            self.write_prefix();
            self.push_span(&name, self.bold > 0, self.italic > 0, false, Some(&src));
        } else {
            self.inline(&name, false);
            if shows(&src) {
                self.inline(&format!(" ({src})"), false);
            }
        }
    }

    // Blocks.

    /// Ends the open paragraph or list text.
    fn flush_text(&mut self) {
        if self.prefix.as_ref().is_some_and(|p| !p.marker.is_empty()) {
            self.write_prefix();
        }
        self.prefix = None;
        self.pending = 0;
        let mut spans = mem::take(&mut self.spans);
        while let Some(last) = spans.last_mut() {
            let kept = last.text.trim_end().len();
            last.text.truncate(kept);
            if !last.text.is_empty() {
                break;
            }
            spans.pop();
        }
        if !spans.is_empty() {
            self.push_block(Block::Text(spans));
        }
    }

    fn push_block(&mut self, block: Block) {
        if let Some(alert) = &mut self.alert {
            let text = block.plain();
            if text.is_empty() || alert.full {
                return;
            }
            if !alert.text.is_empty() {
                alert.text.push('\n');
            }
            let room = MAX_ALERT_BYTES.saturating_sub(alert.text.len());
            let fit = text.floor_char_boundary(room);
            alert.text.push_str(&text[..fit]);
            if fit < text.len() {
                alert.text.push_str(ELLIPSIS);
                alert.full = true;
                self.cut = true;
            }
            return;
        }
        let cost = NODE + block.cost();
        if self.nodes == 0 || cost > self.bytes {
            self.stop();
            return;
        }
        self.nodes -= 1;
        self.bytes -= cost;
        if let Some(top) = self.stack.last_mut() {
            top.push(block.build());
        }
    }

    fn end_heading(&mut self) {
        let Some((level, title)) = self.heading.take() else {
            return;
        };
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        self.push_block(match level {
            HeadingLevel::H1 | HeadingLevel::H2 => Block::Heading(title),
            _ => Block::Label(title),
        });
    }

    fn code_text(&mut self, text: &str) {
        let Some(mut code) = self.code.take() else {
            return;
        };
        let mut room = self.room();
        for line in text.split_inclusive('\n') {
            if code.cut {
                break;
            }
            if code.lines >= MAX_CODE_LINES {
                code.text.push_str(ELLIPSIS);
                code.cut = true;
                self.cut = true;
                break;
            }
            if line.len() > room {
                code.text.push_str(&line[..line.floor_char_boundary(room)]);
                code.text.push_str(ELLIPSIS);
                code.cut = true;
                self.stop();
                break;
            }
            code.text.push_str(line);
            room -= line.len();
            self.pending += line.len();
            if line.ends_with('\n') {
                code.lines += 1;
            }
        }
        self.code = Some(code);
    }

    fn end_code(&mut self) {
        let Some(code) = self.code.take() else {
            return;
        };
        self.pending = 0;
        let text = code.text.trim_end_matches('\n');
        if !text.is_empty() {
            self.push_block(Block::Code {
                text: text.to_string(),
                language: code.language,
            });
        }
    }

    fn end_html(&mut self) {
        let Some(html) = self.html.take() else {
            return;
        };
        let text = tidy(&strip_tags(&html));
        self.push_span(&text, false, false, false, None);
        self.flush_text();
    }

    fn open_quote(&mut self, kind: Option<BlockQuoteKind>) {
        self.flush_text();
        let lists = mem::take(&mut self.lists);
        let quote = match kind {
            Some(kind) if self.alert.is_none() => {
                let (tone, title) = match kind {
                    BlockQuoteKind::Note => (Tone::Info, strings::t("alert-note")),
                    BlockQuoteKind::Tip => (Tone::Success, strings::t("alert-tip")),
                    BlockQuoteKind::Important => (Tone::Accent, strings::t("alert-important")),
                    BlockQuoteKind::Warning => (Tone::Warning, strings::t("alert-warning")),
                    BlockQuoteKind::Caution => (Tone::Danger, strings::t("alert-caution")),
                };
                self.alert = Some(Alert {
                    tone,
                    title,
                    text: String::new(),
                    full: false,
                });
                Quote::Alert
            }
            _ if self.alert.is_none()
                && self.stack.len() <= MAX_QUOTE_DEPTH
                && self.nodes >= 2
                && self.bytes >= 2 * NODE =>
            {
                self.nodes -= 1;
                self.bytes -= NODE;
                self.stack.push(Vec::new());
                Quote::Card
            }
            _ => Quote::Flat,
        };
        self.quotes.push((quote, lists));
    }

    fn close_quote(&mut self) {
        self.flush_text();
        let Some((quote, lists)) = self.quotes.pop() else {
            return;
        };
        self.lists = lists;
        match quote {
            Quote::Card => {
                if self.stack.len() < 2 {
                    return;
                }
                let children = self.stack.pop().unwrap_or_default();
                if children.is_empty() {
                    self.nodes += 1;
                    self.bytes += NODE;
                } else if let Some(top) = self.stack.last_mut() {
                    top.push(card().children(children));
                }
            }
            Quote::Alert => {
                if let Some(alert) = self.alert.take() {
                    let text = alert.text.trim();
                    if !text.is_empty() {
                        self.push_block(Block::Callout {
                            tone: alert.tone,
                            title: alert.title,
                            text: text.to_string(),
                        });
                    }
                }
            }
            Quote::Flat => {}
        }
    }

    // Tables.

    fn end_cell(&mut self) {
        let cell = mem::take(&mut self.spans);
        let Some(table) = &mut self.table else {
            return;
        };
        // What the cell costs as a line of a row's text node: its spans,
        // the column name in bold and a line break.
        let name = table
            .head
            .get(table.row.len())
            .map_or(0, |c| plain(c).len());
        self.held += self.pending + name + 2 + 2 * ELEMENT + 1;
        self.pending = 0;
        table.row.push(cell);
        if self.room() == 0 {
            self.stop();
        }
    }

    fn end_row(&mut self) {
        let Some(table) = &mut self.table else {
            return;
        };
        let row = mem::take(&mut table.row);
        table.rows.push(row);
        self.held += NODE;
        if table.rows.len() >= MAX_TABLE_ROWS {
            self.stop();
        }
    }

    fn end_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        self.held = 0;
        self.pending = 0;
        let cell_text = |cell: &Vec<Span>| plain(cell).trim().to_string();
        let columns: Vec<String> = table.head.iter().map(cell_text).collect();
        let small = !columns.is_empty()
            && columns.len() <= TABLE_COLUMNS
            && !table.rows.is_empty()
            && table.rows.len() <= TABLE_ROWS
            && self.alert.is_none()
            && table
                .head
                .iter()
                .chain(table.rows.iter().flatten())
                .all(|cell| {
                    let text = cell_text(cell);
                    cell.iter().all(|s| s.link.is_none())
                        && text.chars().count() <= TABLE_CELL_CHARS
                        && !text.contains('\n')
                });
        if small {
            let rows = table
                .rows
                .iter()
                .map(|row| {
                    (0..columns.len())
                        .map(|i| row.get(i).map(cell_text).unwrap_or_default())
                        .collect()
                })
                .collect();
            self.push_block(Block::Table { columns, rows });
            return;
        }
        if table.rows.is_empty() {
            let line = columns.join(" | ");
            if !line.trim().is_empty() {
                self.push_block(Block::Text(vec![span(line)]));
            }
            return;
        }
        for row in table.rows {
            let mut spans: Vec<Span> = Vec::new();
            for (i, cell) in row.into_iter().enumerate() {
                if plain(&cell).trim().is_empty() {
                    continue;
                }
                if !spans.is_empty() {
                    spans.push(span("\n"));
                }
                if let Some(name) = columns.get(i).filter(|name| !name.is_empty()) {
                    spans.push(Span {
                        bold: true,
                        ..span(format!("{name}: "))
                    });
                }
                spans.extend(cell);
            }
            if !spans.is_empty() {
                self.push_block(Block::Text(spans));
            }
            if self.full {
                break;
            }
        }
    }

    /// Closes whatever is still open and returns the root's nodes.
    fn finish(mut self) -> Vec<Builder> {
        self.link = None;
        self.image = None;
        self.end_heading();
        self.end_code();
        if self.html.is_some() {
            self.end_html();
        }
        if let Some(table) = &mut self.table {
            let cell = mem::take(&mut self.spans);
            if !cell.is_empty() {
                table.row.push(cell);
            }
            let row = mem::take(&mut table.row);
            if !row.is_empty() {
                if table.head.is_empty() {
                    table.head = row;
                } else {
                    table.rows.push(row);
                }
            }
            self.end_table();
        }
        self.flush_text();
        while !self.quotes.is_empty() {
            self.close_quote();
        }
        self.stack.swap_remove(0)
    }
}

// HTML.

/// `html` without its comments and tags, with the common entities decoded.
/// Line-level tags leave a line break; an image leaves its alt text.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("<!--") {
            rest = tail.find("-->").map_or("", |end| &tail[end + 3..]);
            continue;
        }
        let is_tag = tail[1..]
            .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        match tail.find('>') {
            Some(end) if is_tag => {
                tag_text(&tail[1..end], &mut out);
                rest = &tail[end + 1..];
            }
            _ => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    decode_entities(out)
}

/// What a tag leaves behind. `inner` is the text between `<` and `>`.
fn tag_text(inner: &str, out: &mut String) {
    let closing = inner.starts_with('/');
    let name: String = inner
        .trim_start_matches('/')
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match name.as_str() {
        "br" | "hr" => out.push('\n'),
        "img" => out.push_str(attribute(inner, "alt").unwrap_or(&strings::t("image"))),
        "li" if !closing => out.push_str("\n\u{2022} "),
        "td" | "th" if closing => out.push(' '),
        "p" | "div" | "details" | "summary" | "tr" | "table" | "ul" | "ol" | "li"
        | "blockquote" | "pre" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => out.push('\n'),
        _ => {}
    }
}

/// The value of an attribute of a tag, when it has one.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!(" {name}="))? + name.len() + 2;
    let value = &tag[at..];
    let value = match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split(quote).next()?,
        _ => value.split_whitespace().next()?,
    };
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn decode_entities(text: String) -> String {
    if !text.contains('&') {
        return text;
    }
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// Lines without trailing blanks, runs of empty lines as one, no empty
/// lines at either end.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        blank = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use parla_client_plugin_sdk::view::{self, NodeKind, ViewTree, column};

    use super::*;

    thread_local! {
        /// The fake host the strings are read from; one per test thread.
        static HOST: parla_client_plugin_sdk::testing::FakeHost = crate::tests::host_signed_out();
    }

    /// [`super::render`] with the plugin catalog loaded.
    fn render(markdown: &str, limits: Limits, url: &str) -> Vec<Builder> {
        HOST.with(|_| ());
        super::render(markdown, limits, url)
    }

    const URL: &str = "https://github.com/northwind/parla/pull/385";
    const PR_BODY: &str = include_str!("../tests/fixtures/pr-body.md");
    const ROOMY: Limits = Limits {
        nodes: 1_000,
        bytes: 128 * 1024,
    };

    fn tree_in(markdown: &str, limits: Limits) -> ViewTree {
        let tree = column().children(render(markdown, limits, URL)).build();
        view::validate(&tree).unwrap();
        assert!(tree.nodes.len() - 1 <= limits.nodes, "{}", tree.nodes.len());
        assert!(
            view::size(&tree) - NODE <= limits.bytes,
            "{} bytes",
            view::size(&tree)
        );
        for span in spans(&tree) {
            if let Some(link) = &span.link {
                assert!(opens(link), "a dead link span: {link}");
            }
        }
        tree
    }

    fn tree(markdown: &str) -> ViewTree {
        tree_in(markdown, ROOMY)
    }

    /// The node kinds under the root.
    fn kinds(markdown: &str) -> Vec<NodeKind> {
        tree(markdown)
            .nodes
            .into_iter()
            .skip(1)
            .map(|n| n.kind)
            .collect()
    }

    fn spans(tree: &ViewTree) -> Vec<&Span> {
        tree.nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Text(spans) => Some(spans),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// The text of every `text` node.
    fn lines(tree: &ViewTree) -> Vec<String> {
        tree.nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Text(spans) => Some(plain(spans)),
                _ => None,
            })
            .collect()
    }

    fn links(tree: &ViewTree) -> Vec<(String, String)> {
        spans(tree)
            .into_iter()
            .filter_map(|s| Some((s.text.clone(), s.link.clone()?)))
            .collect()
    }

    fn styled(text: &str, bold: bool, italic: bool, code: bool) -> Span {
        Span {
            bold,
            italic,
            code,
            ..span(text)
        }
    }

    /// True when the tree ends with the link to the whole text.
    fn ends_with_the_link(tree: &ViewTree) -> bool {
        matches!(
            &tree.nodes.last().unwrap().kind,
            NodeKind::Text(spans)
                if spans.len() == 1
                    && spans[0].text == "Show on GitHub"
                    && spans[0].link.as_deref() == Some(URL)
        )
    }

    #[test]
    fn headings_by_level() {
        assert_eq!(
            kinds("# One\n\n## Two\n\n### Three `code` and *more*\n\n###### Six\n\nSetext\n==="),
            [
                NodeKind::Heading("One".into()),
                NodeKind::Heading("Two".into()),
                NodeKind::Label("Three code and more".into()),
                NodeKind::Label("Six".into()),
                NodeKind::Heading("Setext".into()),
            ]
        );
    }

    #[test]
    fn emphasis_and_inline_code_are_spans() {
        assert_eq!(
            kinds("plain **bold** *italic* ***both*** `let x = 1;` end"),
            [NodeKind::Text(vec![
                span("plain "),
                styled("bold", true, false, false),
                span(" "),
                styled("italic", false, true, false),
                span(" "),
                styled("both", true, true, false),
                span(" "),
                styled("let x = 1;", false, false, true),
                span(" end"),
            ])]
        );
        // No raw markers are left, and strikethrough keeps its tildes: there
        // is no span style to draw it with.
        assert_eq!(lines(&tree("__a__ _b_ ~~c~~")), ["a b ~~c~~"]);
    }

    #[test]
    fn paragraphs_and_line_breaks() {
        assert_eq!(
            lines(&tree("first line\nsecond line\n\nnext paragraph")),
            ["first line\nsecond line", "next paragraph"]
        );
        assert!(kinds("").is_empty());
        assert!(kinds(" \n\n \n").is_empty());
    }

    #[test]
    fn fenced_code_keeps_its_language() {
        let nodes = kinds(
            "```rust\nfn main() {\n    run();\n}\n```\n\n```\nplain\n```\n\n    indented\n\n```Shell title=\"x\"\ngh pr view\n```",
        );
        let code: Vec<(&str, Option<&str>)> = nodes
            .iter()
            .map(|kind| match kind {
                NodeKind::Code(c) => (c.text.as_str(), c.language.as_deref()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            code,
            [
                ("fn main() {\n    run();\n}", Some("rust")),
                ("plain", None),
                ("indented", None),
                ("gh pr view", Some("shell")),
            ]
        );
    }

    #[test]
    fn a_long_code_block_is_cut_with_the_link() {
        let body = format!(
            "```text\n{}```\n\nafter",
            "line\n".repeat(MAX_CODE_LINES + 50)
        );
        let tree = tree(&body);
        let NodeKind::Code(code) = &tree.nodes[1].kind else {
            panic!("{:?}", tree.nodes[1].kind);
        };
        assert_eq!(code.text.lines().count(), MAX_CODE_LINES + 1);
        assert!(code.text.ends_with(ELLIPSIS));
        // The rest of the text is still shown.
        assert!(lines(&tree).contains(&"after".to_string()));
        assert!(ends_with_the_link(&tree));
    }

    #[test]
    fn nested_lists_are_lines_with_markers() {
        let tree = tree(
            "- one\n  - two\n    - three\n  - four\n- five\n\n1. first\n2. second\n   1. inner\n3. third\n\nbetween\n\n7. seven\n8. eight",
        );
        assert_eq!(
            lines(&tree),
            [
                "\u{2022} one\n\
                 \u{a0}\u{a0}\u{a0}\u{a0}\u{25e6} two\n\
                 \u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{25e6} three\n\
                 \u{a0}\u{a0}\u{a0}\u{a0}\u{25e6} four\n\
                 \u{2022} five",
                "1. first\n2. second\n\u{a0}\u{a0}\u{a0}\u{a0}1. inner\n3. third",
                "between",
                "7. seven\n8. eight",
            ]
        );
        // One text node a list, whatever its depth.
        assert_eq!(tree.nodes.len(), 5);
    }

    #[test]
    fn list_items_keep_spans_paragraphs_and_blocks() {
        let tree = tree(
            "- **bold** item with `code`\n\n  second paragraph\n- before\n\n  ```sh\n  make\n  ```\n\n  after\n- last",
        );
        let kinds: Vec<&NodeKind> = tree.nodes.iter().skip(1).map(|n| &n.kind).collect();
        assert_eq!(kinds.len(), 3, "{kinds:#?}");
        let NodeKind::Text(first) = kinds[0] else {
            panic!("{:?}", kinds[0]);
        };
        assert_eq!(first[1], styled("bold", true, false, false));
        assert_eq!(first[3], styled("code", false, false, true));
        assert_eq!(
            plain(first),
            "\u{2022} bold item with code\n\u{a0}\u{a0}\u{a0}second paragraph\n\u{2022} before"
        );
        assert!(matches!(kinds[1], NodeKind::Code(c) if c.text == "make"));
        assert_eq!(lines(&tree)[1], "\u{a0}\u{a0}\u{a0}after\n\u{2022} last");
    }

    #[test]
    fn task_lists_show_their_boxes() {
        assert_eq!(
            lines(&tree(
                "- [ ] todo\n- [x] done\n  - [X] nested done\n- plain\n\n1. [ ] numbered"
            )),
            [
                "\u{25a1} todo\n\u{2713} done\n\u{a0}\u{a0}\u{a0}\u{a0}\u{2713} nested done\n\u{2022} plain",
                "\u{25a1} numbered",
            ]
        );
    }

    #[test]
    fn links_the_app_opens_are_link_spans() {
        let tree = tree(
            "See [the pull request](https://github.com/northwind/parla/pull/7), \
             [a gist](https://gist.github.com/mvidal/0a1b2c) and \
             <https://github.com/northwind/parla>.\n\n\
             Bare: https://github.com/northwind/parla/issues/9. Done.",
        );
        assert_eq!(
            links(&tree),
            [
                (
                    "the pull request".to_string(),
                    "https://github.com/northwind/parla/pull/7".to_string()
                ),
                (
                    "a gist".to_string(),
                    "https://gist.github.com/mvidal/0a1b2c".to_string()
                ),
                (
                    "https://github.com/northwind/parla".to_string(),
                    "https://github.com/northwind/parla".to_string()
                ),
                (
                    "https://github.com/northwind/parla/issues/9".to_string(),
                    "https://github.com/northwind/parla/issues/9".to_string()
                ),
            ]
        );
        assert_eq!(
            lines(&tree),
            [
                "See the pull request, a gist and https://github.com/northwind/parla.",
                "Bare: https://github.com/northwind/parla/issues/9. Done.",
            ]
        );
    }

    #[test]
    fn links_to_other_places_are_text_with_the_address() {
        let tree = tree(
            "Read [the docs](https://example.com/guide), <https://example.org/x>, \
             [mail us](mailto:team@example.com), [the readme](docs/README.md), \
             [top](#summary) and [a trick](javascript:alert(1)).\n\n\
             Bare https://example.com/y stays text.",
        );
        assert!(links(&tree).is_empty(), "{:?}", links(&tree));
        assert_eq!(
            lines(&tree),
            [
                "Read the docs (https://example.com/guide), https://example.org/x, \
                 mail us (team@example.com), the readme, top and a trick.",
                "Bare https://example.com/y stays text.",
            ]
        );
    }

    #[test]
    fn look_alike_hosts_are_not_link_spans() {
        for url in [
            "http://github.com/northwind/parla",
            "https://github.com.example.net/northwind",
            "https://github.com@example.net/northwind",
            "https://github.com:8443/northwind",
            "https://api.github.com/repos",
            "https://raw.githubusercontent.com/northwind/parla/main/a.png",
            "https://example.net/https://github.com/",
            "//github.com/northwind",
            "github.com/northwind",
        ] {
            assert!(!opens(url), "{url}");
            let tree = tree(&format!("[here]({url}) and {url}"));
            assert!(links(&tree).is_empty(), "{url}");
        }
        for url in [
            "https://github.com",
            "https://github.com/",
            "https://GitHub.com/northwind/parla",
            "https://github.com/northwind/parla/pull/1#issuecomment-2",
            "https://gist.github.com/mvidal/0a1b2c",
        ] {
            assert!(opens(url), "{url}");
        }
    }

    #[test]
    fn images_are_their_alt_text() {
        let tree = tree(
            "![a diagram](https://example.com/d.png) ![](https://example.com/e.png) \
             ![shot](https://github.com/user-attachments/assets/1b2c) \
             [![build](https://example.com/badge.svg)](https://github.com/northwind/parla/actions)",
        );
        assert_eq!(
            lines(&tree),
            ["a diagram (https://example.com/d.png) Image (https://example.com/e.png) shot build"]
        );
        assert_eq!(
            links(&tree),
            [
                (
                    "shot".to_string(),
                    "https://github.com/user-attachments/assets/1b2c".to_string()
                ),
                (
                    "build".to_string(),
                    "https://github.com/northwind/parla/actions".to_string()
                ),
            ]
        );
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| matches!(n.kind, NodeKind::Image(_)))
        );
    }

    #[test]
    fn a_small_table_is_a_table_node() {
        assert_eq!(
            kinds(
                "| Check | Result |\n|---|:-:|\n| build | **ok** |\n| lint | `2 warnings` |\n| docs |"
            ),
            [NodeKind::Table(view::TableBlock {
                columns: vec!["Check".into(), "Result".into()],
                rows: vec![
                    vec!["build".into(), "ok".into()],
                    vec!["lint".into(), "2 warnings".into()],
                    vec!["docs".into(), String::new()],
                ],
                selectable: false,
                load_more: false,
            })]
        );
    }

    #[test]
    fn a_table_the_host_would_cut_is_text_by_row() {
        // A long cell, a link in a cell, or more than four columns.
        let tree = tree(
            "| Platform | Result |\n|---|---|\n\
             | macOS | Every scenario passes on the final tree, twice |\n\
             | Linux | [run 12](https://github.com/northwind/parla/actions/runs/12) |\n\n\
             | a | b | c | d | e |\n|---|---|---|---|---|\n| 1 | 2 |  | 4 | 5 |",
        );
        assert_eq!(
            lines(&tree),
            [
                "Platform: macOS\nResult: Every scenario passes on the final tree, twice",
                "Platform: Linux\nResult: run 12",
                "a: 1\nb: 2\nd: 4\ne: 5",
            ]
        );
        assert_eq!(links(&tree).len(), 1);
        assert!(
            spans(&tree)
                .iter()
                .any(|s| s.bold && s.text == "Platform: ")
        );
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| matches!(n.kind, NodeKind::Table(_)))
        );
    }

    #[test]
    fn a_quote_is_a_card_around_its_content() {
        let tree = tree("> quoted **text**\n> second line\n>\n> - item\n>\n> > deeper\n\nreply");
        let kinds: Vec<&NodeKind> = tree.nodes.iter().map(|n| &n.kind).collect();
        assert!(matches!(kinds[1], NodeKind::Card));
        assert_eq!(tree.nodes[2].parent, Some(1));
        assert!(matches!(kinds[4], NodeKind::Card));
        assert_eq!(tree.nodes[4].parent, Some(1));
        assert_eq!(tree.nodes[5].parent, Some(4));
        assert_eq!(tree.nodes[6].parent, Some(0));
        assert_eq!(
            lines(&tree),
            [
                "quoted text\nsecond line",
                "\u{2022} item",
                "deeper",
                "reply"
            ]
        );
    }

    #[test]
    fn a_github_alert_is_a_callout() {
        let nodes = kinds(
            "> [!WARNING]\n> Back up **first**. See [the guide](https://github.com/northwind/parla).\n>\n> - then run it\n\n> [!NOTE]\n> Short.",
        );
        assert_eq!(
            nodes,
            [
                NodeKind::Callout(view::CalloutBlock {
                    tone: Tone::Warning,
                    title: Some("Warning".into()),
                    text: "Back up first. See the guide (https://github.com/northwind/parla).\n\u{2022} then run it".into(),
                }),
                NodeKind::Callout(view::CalloutBlock {
                    tone: Tone::Info,
                    title: Some("Note".into()),
                    text: "Short.".into(),
                }),
            ]
        );
    }

    #[test]
    fn a_rule_is_a_divider() {
        assert_eq!(
            kinds("above\n\n---\n\nbelow"),
            [
                NodeKind::Text(vec![span("above")]),
                NodeKind::Divider,
                NodeKind::Text(vec![span("below")]),
            ]
        );
    }

    #[test]
    fn html_comments_are_dropped_and_tags_stripped() {
        let tree = tree(
            "<!-- Describe the change.\n\nSeveral lines. -->\n\n\
             Visible <!-- inline note --> text with <kbd>Ctrl</kbd>+<kbd>K</kbd><br>and a break.\n\n\
             <details>\n<summary>More &amp; <b>more</b></summary>\n\nInside **details**.\n\n</details>\n\n\
             <p align=\"center\"><img alt=\"The panel\" src=\"https://example.com/p.png\" width=\"400\"></p>\n\n\
             <script>alert(1)</script>\n\n\
             a < b and 1 <2",
        );
        let all = lines(&tree);
        assert_eq!(
            all,
            [
                "Visible  text with Ctrl+K\nand a break.",
                "More & more",
                "Inside details.",
                "The panel",
                "alert(1)",
                "a < b and 1 <2",
            ]
        );
        assert!(!all.iter().any(|line| line.contains("Describe")));
    }

    #[test]
    fn crlf_bodies_read_like_lf_ones() {
        assert_eq!(
            kinds("## Title\r\n\r\n- [x] done\r\n- [ ] todo\r\n\r\n```sh\r\nmake\r\n```\r\n"),
            kinds("## Title\n\n- [x] done\n- [ ] todo\n\n```sh\nmake\n```\n")
        );
    }

    /// 300 KB of each kind of content.
    fn huge_bodies() -> Vec<(&'static str, String)> {
        let fill = |unit: &str| unit.repeat(300 * 1024 / unit.len() + 1);
        vec![
            ("paragraphs", fill("A sentence of plain words, again.\n\n")),
            ("one paragraph", fill("word ")),
            ("one line", fill("x")),
            ("wide characters", fill("\u{65e5}\u{672c}\u{8a9e} ")),
            (
                "styled",
                fill("**bold** *it* `code` [l](https://github.com/a/b) "),
            ),
            ("other links", fill("[docs](https://example.com/a) ")),
            ("headings", fill("# Title\n\n### Sub\n\n")),
            ("list", fill("- item with `code`\n  - nested\n")),
            ("tasks", fill("- [x] done\n")),
            ("code", format!("```rust\n{}```\n", fill("let x = 1;\n"))),
            ("code line", format!("```\n{}\n```\n", fill("x"))),
            ("code blocks", fill("```\nx\n```\n\n")),
            ("small tables", fill("| a | b |\n|---|---|\n| 1 | 2 |\n\n")),
            (
                "long table",
                format!("| a | b |\n|---|---|\n{}", fill("| one | two |\n")),
            ),
            (
                "wide table",
                format!(
                    "| a | b | c | d | e | f |\n|---|---|---|---|---|---|\n{}",
                    fill("| 1 | 2 | 3 | 4 | 5 | https://github.com/a/b |\n")
                ),
            ),
            ("quotes", fill("> quoted\n\n")),
            ("nested quotes", fill("> ")),
            ("one quote", fill("> line\n")),
            ("alerts", fill("> [!NOTE]\n> text\n\n")),
            ("one alert", format!("> [!TIP]\n{}", fill("> text\n"))),
            ("rules", fill("---\n\n")),
            ("html", fill("<p>text</p>\n\n")),
            ("comment", format!("<!-- {} -->", fill("hidden "))),
            ("images", fill("![alt](https://example.com/a.png) ")),
        ]
    }

    #[test]
    fn a_300_kb_body_stays_within_the_budget() {
        for limits in [
            Limits {
                nodes: 250,
                bytes: 24 * 1024,
            },
            Limits {
                nodes: 24,
                bytes: 3 * 1024,
            },
            Limits {
                nodes: 3,
                bytes: 200,
            },
        ] {
            for (name, body) in huge_bodies() {
                assert!(body.len() >= 300 * 1024, "{name}");
                // `tree_in` checks the node count, the bytes and the links.
                let tree = tree_in(&body, limits);
                assert!(ends_with_the_link(&tree), "{name} at {limits:?}");
                // A comment and quotes of nothing have nothing to show.
                if name != "comment" && name != "nested quotes" {
                    assert!(tree.nodes.len() > 2, "{name} at {limits:?} shows nothing");
                }
            }
        }
    }

    #[test]
    fn a_budget_too_small_for_the_link_shows_nothing() {
        for limits in [
            Limits {
                nodes: 0,
                bytes: 1_000,
            },
            Limits {
                nodes: 5,
                bytes: 40,
            },
        ] {
            assert!(render("some text", limits, URL).is_empty());
        }
        // Room for the link only.
        let tree = tree_in(
            "some text",
            Limits {
                nodes: 1,
                bytes: 1_000,
            },
        );
        assert_eq!(tree.nodes.len(), 2);
        assert!(ends_with_the_link(&tree));
    }

    #[test]
    fn a_cut_text_without_a_github_address_says_so_in_plain_text() {
        let limits = Limits {
            nodes: 4,
            bytes: 300,
        };
        let nodes = render(&"word ".repeat(500), limits, "https://example.com/x");
        let tree = column().children(nodes).build();
        assert!(links(&tree).is_empty(), "{:?}", links(&tree));
        assert_eq!(lines(&tree).last().unwrap(), &strings::t("text-cut"));
    }

    #[test]
    fn a_pull_request_template_body() {
        let tree = tree(PR_BODY);
        assert!(
            !ends_with_the_link(&tree),
            "the fixture fits a roomy budget"
        );
        let headings: Vec<&str> = tree
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Heading(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings[..3],
            ["Summary", "Plan task or issue", "Type of change (pick one)"]
        );
        assert!(headings.contains(&"Screenshots and visual diff"));

        let all = lines(&tree);
        let text = all.join("\n");
        // The checklist: one text node, a line per box.
        let types = all
            .iter()
            .find(|line| line.starts_with("\u{2713} feat: new user-facing feature"))
            .expect("the type list");
        assert_eq!(types.lines().count(), 10);
        assert_eq!(
            types.lines().filter(|l| l.starts_with('\u{25a1}')).count(),
            9
        );
        // No markdown is left as raw text.
        for raw in ["## ", "- [x]", "- [ ]", "|---", "![](", "<!--", "`feat`"] {
            assert!(!text.contains(raw), "raw `{raw}`");
        }
        // Code spans.
        assert!(spans(&tree).iter().any(|s| s.code && s.text == "gh"));
        assert!(
            spans(&tree)
                .iter()
                .any(|s| s.code && s.text == "plugins.<id>.exec.<program>")
        );
        // The seven-column screenshot table: a text node per row, with the
        // image addresses (another host) as plain text.
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| matches!(n.kind, NodeKind::Table(_)))
        );
        let row = all
            .iter()
            .find(|line| line.starts_with("Platform: macOS\nTheme: light\n"))
            .expect("the light row");
        assert!(row.contains("Link previews: Image (https://raw.githubusercontent.com/northwind/"));
        assert_eq!(row.lines().count(), 7);
        // Nothing in it is a link the app would refuse.
        assert!(links(&tree).is_empty(), "{:?}", links(&tree));
    }

    #[test]
    fn the_template_body_fits_the_panel_budget_or_ends_with_the_link() {
        let limits = Limits {
            nodes: 250,
            bytes: 24 * 1024,
        };
        let tree = tree_in(PR_BODY, limits);
        assert!(tree.nodes.len() > 20);
        if view::size(&tree) + 2_048 < limits.bytes {
            assert!(!ends_with_the_link(&tree));
        }
    }
}
