//! The message body as plain, renderable data: [`block_node`] resolves a
//! [`Block`] against a workspace (member, channel and group names, dates)
//! into a [`Node`] tree of [`TextNode`] runs. No UI types: the desktop draws
//! it with GPUI and the phone apps from the same tree.

use std::ops::Range;
use std::sync::Arc;

use i18n::Localizer;
use jiff::{Timestamp, tz::TimeZone};
use settings::Clock;

use crate::{
    Block, Broadcast, CallCard, Card, CellControl, Chart, CodeLink, ColumnAlign, Columns,
    ContextItem, Control, Conversation, ConversationId, GridLines, ImageRef, Inline, ListStyle,
    Member, Style, Tile, UserGroup, UserId, WorkspaceState,
};

/// Hair spaces inside an inline code span. A text highlight paints only the
/// glyphs its range covers, so these give the chip small horizontal padding.
pub const CODE_PAD: &str = "\u{2009}";

/// What a text node's names are resolved from: the workspace's members,
/// conversations, user groups and custom emoji.
pub trait SpanSource {
    fn member(&self, id: &UserId) -> Option<&Member>;
    fn self_user(&self) -> Option<&UserId>;
    fn conversation(&self, _id: &ConversationId) -> Option<&Conversation> {
        None
    }
    fn user_group(&self, _id: &str) -> Option<&UserGroup> {
        None
    }
    /// Image of the custom emoji `shortcode`, if the workspace has one.
    /// Called while building, so implementations look it up, not copy the table.
    fn custom_emoji_image(&self, _shortcode: &str) -> Option<ImageRef> {
        None
    }
}

impl SpanSource for WorkspaceState {
    fn member(&self, id: &UserId) -> Option<&Member> {
        self.members.get(id)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.self_user.as_ref()
    }
    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.conversations.get(id)
    }
    fn user_group(&self, id: &str) -> Option<&UserGroup> {
        self.user_groups.get(id)
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<ImageRef> {
        self.custom_emoji.get(shortcode).map(|e| e.image.clone())
    }
}

/// Everything [`text_node`] and [`block_node`] read.
#[derive(Clone, Copy)]
pub struct SpanCx<'a> {
    pub source: &'a dyn SpanSource,
    /// Active language, for dates and the unknown-name text.
    pub localizer: &'a Localizer,
    pub tz: &'a TimeZone,
    pub clock: Clock,
    /// Custom emoji get an image role (the surface can draw them inline).
    pub custom_emoji_images: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Code,
    Link(Arc<str>),
    Mention {
        me: bool,
        /// The mentioned person; `None` for broadcasts.
        user: Option<UserId>,
    },
    /// A mention of a user group; a click opens the group.
    Group {
        me: bool,
        id: Arc<str>,
    },
    Conversation(ConversationId),
    /// A custom emoji whose image is known; the text is `:shortcode:`.
    CustomEmoji(ImageRef),
    /// The "(edited)" mark appended to a message, in the subtle colour.
    Subtle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub style: Style,
    pub role: Option<Role>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextNode {
    pub text: String,
    pub spans: Vec<Span>,
}

impl TextNode {
    /// Appends `s`; a span records it when it is styled or has a role.
    pub fn push(&mut self, s: &str, style: Style, role: Option<Role>) {
        let start = self.text.len();
        self.text.push_str(s);
        if style != Style::default() || role.is_some() {
            self.spans.push(Span {
                range: start..self.text.len(),
                style,
                role,
            });
        }
    }

    /// The text as consecutive runs (plain stretches included) without byte
    /// ranges, for surfaces that build their own attributed text.
    pub fn runs(&self) -> Vec<(&str, Style, Option<&Role>)> {
        let mut out = Vec::with_capacity(self.spans.len() * 2 + 1);
        let mut at = 0;
        for s in &self.spans {
            if s.range.start > at {
                out.push((&self.text[at..s.range.start], Style::default(), None));
            }
            out.push((&self.text[s.range.clone()], s.style, s.role.as_ref()));
            at = s.range.end;
        }
        if at < self.text.len() {
            out.push((&self.text[at..], Style::default(), None));
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(TextNode),
    /// The title line of a link unfurl or attachment card.
    CardTitle(TextNode),
    Heading(TextNode),
    /// Raw code and its fence language; the surface highlights it.
    Code {
        lang: Option<Arc<str>>,
        text: Arc<str>,
        links: Arc<[CodeLink]>,
    },
    Quote(Vec<Node>),
    List {
        indent: u8,
        items: Vec<(String, TextNode)>,
    },
    /// Read-only check list items (a canvas checklist), each drawn as a check
    /// box then its text; `checked` is the state of all of `items`.
    Check {
        indent: u8,
        checked: bool,
        items: Vec<TextNode>,
    },
    Divider,
    Image {
        source: ImageRef,
        alt: String,
    },
    /// Muted single line of context items.
    Context(Vec<Node>),
    Section {
        text: Vec<Node>,
        fields: Vec<TextNode>,
        accessory: Option<Box<Node>>,
    },
    /// An app's controls; the surface decides whether they are live.
    Actions(Vec<Control>),
    /// A card's fields, a label over its value in a two-column grid.
    Fields(Vec<(TextNode, TextNode)>),
    Table {
        header: bool,
        rows: Vec<Vec<TextNode>>,
        /// [`crate::Block::Table`]'s controls.
        controls: Vec<CellControl>,
    },
    Card {
        color: Option<u32>,
        children: Vec<Node>,
    },
    /// Blocks side by side, in rows of cells.
    Columns {
        label: Option<TextNode>,
        lines: GridLines,
        rows: Vec<Vec<ColumnNode>>,
    },
    /// Boxed items next to each other, each with its own content.
    Tiles(Vec<Vec<Node>>),
    /// The data of a chart; the surface draws it.
    Chart(Arc<Chart>),
    /// A live call or third-party call card, resolved by the surface.
    Call(CallCard),
    /// Content Parla cannot show, with the text it carries (may be empty).
    /// The surface always shows that something is missing.
    Fallback(String),
}

/// One cell of [`Node::Columns`].
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnNode {
    pub share: u8,
    pub align: ColumnAlign,
    pub children: Vec<Node>,
}

/// A user's display name, the message's own label, or the localized unknown.
pub fn mention_name(cx: &SpanCx, id: &UserId, label: Option<&str>) -> String {
    cx.source
        .member(id)
        .and_then(crate::sidebar::best_name)
        .map(|n| n.to_string())
        .or_else(|| label.filter(|l| !l.is_empty()).map(str::to_string))
        .unwrap_or_else(|| crate::sidebar::unknown_name(cx.localizer))
}

fn format_date(unix: i64, fallback: &str, cx: &SpanCx) -> String {
    let Ok(t) = Timestamp::from_second(unix) else {
        return fallback.to_string();
    };
    cx.localizer
        .date_time(t, cx.tz, crate::timeline::hour_cycle(cx.clock))
}

/// Resolves inline items into one text and its styled, role-carrying spans.
pub fn text_node(items: &[Inline], cx: &SpanCx) -> TextNode {
    let mut out = TextNode::default();
    let plain = Style::default();
    for i in items {
        match i {
            Inline::Text { text, style } => out.push(text, *style, None),
            Inline::Code(t) => {
                out.push(&format!("{CODE_PAD}{t}{CODE_PAD}"), plain, Some(Role::Code))
            }
            Inline::Link { url, label, style } => out.push(
                label.as_deref().unwrap_or(url),
                *style,
                Some(Role::Link(url.clone())),
            ),
            Inline::User { id, label } => {
                let me = cx.source.self_user() == Some(id);
                let name = mention_name(cx, id, label.as_deref());
                out.push(
                    &format!("@{name}"),
                    plain,
                    Some(Role::Mention {
                        me,
                        user: Some(id.clone()),
                    }),
                );
            }
            Inline::Conversation { id, label } => {
                let name = cx
                    .source
                    .conversation(id)
                    .map(|c| c.name.to_string())
                    .filter(|n| !n.is_empty())
                    .or_else(|| label.as_deref().map(str::to_string))
                    .unwrap_or_else(|| id.0.to_string());
                out.push(
                    &format!("#{name}"),
                    plain,
                    Some(Role::Conversation(id.clone())),
                );
            }
            Inline::Group { id, label } => {
                // The workspace's current handle wins over the label the message carried.
                let group = cx.source.user_group(id);
                let l = group
                    .map(|g| &*g.handle)
                    .filter(|h| !h.is_empty())
                    .or(label.as_deref())
                    .unwrap_or(id);
                let s = if l.starts_with('@') {
                    l.to_string()
                } else {
                    format!("@{l}")
                };
                out.push(
                    &s,
                    plain,
                    Some(Role::Group {
                        me: group.is_some_and(|g| g.is_member),
                        id: id.clone(),
                    }),
                );
            }
            Inline::Broadcast(b) => out.push(
                match b {
                    Broadcast::Here => "@here",
                    Broadcast::Channel => "@channel",
                    Broadcast::Everyone => "@everyone",
                },
                plain,
                Some(Role::Mention {
                    me: false,
                    user: None,
                }),
            ),
            Inline::Emoji(e) => match &e.unicode {
                Some(u) => out.push(u, plain, None),
                None => {
                    let image = cx
                        .custom_emoji_images
                        .then(|| cx.source.custom_emoji_image(&e.shortcode))
                        .flatten()
                        .map(Role::CustomEmoji);
                    out.push(&format!(":{}:", e.shortcode), plain, image)
                }
            },
            Inline::Date { unix, fallback } => {
                out.push(&format_date(*unix, fallback, cx), plain, None)
            }
            Inline::LineBreak => out.push("\n", plain, None),
        }
    }
    out
}

fn card_node(c: &Card, cx: &SpanCx) -> Node {
    let mut children = Vec::new();
    if let Some(t) = &c.thumb {
        children.push(image_node(t, ""));
    }
    if let Some(a) = &c.author {
        children.push(Node::Text(text_node(a, cx)));
    }
    if let Some(t) = &c.title {
        children.push(Node::CardTitle(text_node(std::slice::from_ref(t), cx)));
    }
    children.extend(c.body.iter().map(|b| block_node(b, cx)));
    // The card's fields: a label over each value, in two columns.
    if !c.fields.is_empty() {
        children.push(Node::Fields(
            c.fields
                .iter()
                .map(|(k, v)| {
                    let mut key = TextNode::default();
                    key.push(k, Style::default(), None);
                    (key, text_node(v, cx))
                })
                .collect(),
        ));
    }
    if let Some(i) = &c.image {
        children.push(image_node(i, ""));
    }
    if let Some(f) = &c.footer {
        children.push(Node::Context(vec![Node::Text(text_node(f, cx))]));
    }
    Node::Card {
        color: c.color,
        children,
    }
}

fn plain_node(s: &str, style: Style) -> TextNode {
    let mut t = TextNode::default();
    t.push(s, style, None);
    t
}

const BOLD: Style = Style {
    bold: true,
    italic: false,
    strike: false,
    underline: false,
};

fn columns_node(c: &Columns, cx: &SpanCx) -> Node {
    let cell = |c: &crate::Column| ColumnNode {
        share: c.share,
        align: c.align,
        children: c.blocks.iter().map(|b| block_node(b, cx)).collect(),
    };
    Node::Columns {
        label: c.label.as_deref().map(|l| plain_node(l, BOLD)),
        lines: c.lines,
        rows: c
            .rows
            .iter()
            .map(|r| r.iter().map(cell).collect())
            .collect(),
    }
}

fn tile_nodes(t: &Tile, cx: &SpanCx) -> Vec<Node> {
    let mut out = Vec::new();
    if let Some(p) = &t.picture {
        out.push(image_node(&p.source, &p.alt));
    }
    if !t.title.is_empty() {
        out.push(Node::CardTitle(text_node(&t.title, cx)));
    }
    if !t.subtitle.is_empty() {
        out.push(Node::Context(vec![Node::Text(text_node(&t.subtitle, cx))]));
    }
    out.extend(t.body.iter().map(|b| block_node(b, cx)));
    out
}

fn image_node(source: &ImageRef, alt: &str) -> Node {
    Node::Image {
        source: source.clone(),
        alt: alt.to_string(),
    }
}

/// Resolves one block into a [`Node`].
pub fn block_node(b: &Block, cx: &SpanCx) -> Node {
    match b {
        Block::Paragraph(i) => Node::Text(text_node(i, cx)),
        Block::Heading(i) => Node::Heading(text_node(i, cx)),
        Block::Quote(bs) => Node::Quote(bs.iter().map(|b| block_node(b, cx)).collect()),
        Block::Code { lang, text, links } => Node::Code {
            lang: lang.clone(),
            text: text.clone(),
            links: links.clone(),
        },
        Block::List {
            style: ListStyle::Check { checked },
            indent,
            items,
        } => Node::Check {
            indent: *indent,
            checked: *checked,
            items: items.iter().map(|it| text_node(it, cx)).collect(),
        },
        Block::List {
            style,
            indent,
            items,
        } => Node::List {
            indent: *indent,
            items: items
                .iter()
                .enumerate()
                .map(|(i, it)| {
                    let marker = match style {
                        ListStyle::Bullet => "\u{2022}".to_string(),
                        ListStyle::Ordered { start } => format!("{}.", *start as usize + i),
                        // Handled above (a check box, not a marker).
                        ListStyle::Check { .. } => String::new(),
                    };
                    (marker, text_node(it, cx))
                })
                .collect(),
        },
        Block::Divider => Node::Divider,
        Block::Image { source, alt, .. } => image_node(source, alt),
        Block::Context(items) => Node::Context(
            items
                .iter()
                .map(|i| match i {
                    ContextItem::Text(t) => Node::Text(text_node(t, cx)),
                    ContextItem::Image { source, alt } => image_node(source, alt),
                })
                .collect(),
        ),
        Block::Section {
            text,
            fields,
            accessory,
        } => Node::Section {
            text: text.iter().map(|b| block_node(b, cx)).collect(),
            fields: fields.iter().map(|f| text_node(f, cx)).collect(),
            accessory: accessory.as_ref().map(|a| Box::new(block_node(a, cx))),
        },
        Block::Actions(controls) => Node::Actions(controls.clone()),
        Block::Table {
            header,
            rows,
            controls,
        } => Node::Table {
            header: *header,
            controls: controls.clone(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| text_node(c, cx)).collect())
                .collect(),
        },
        Block::Card(c) => card_node(c, cx),
        Block::Columns(c) => columns_node(c, cx),
        Block::Tiles(tiles) => Node::Tiles(tiles.iter().map(|t| tile_nodes(t, cx)).collect()),
        Block::Chart(c) => Node::Chart(c.clone()),
        Block::Call(c) => Node::Call(c.clone()),
        Block::Unsupported { fallback } => Node::Fallback(fallback.to_string()),
    }
}

/// Appends `suffix` to the last text run inline, in the subtle role; when the
/// last node is not text it gets a line of its own. Edited messages are rare,
/// so the copy is not on the row hot path.
pub fn append_suffix(nodes: &mut Vec<Node>, suffix: &str) {
    if let Some(Node::Text(t) | Node::CardTitle(t)) = nodes.last_mut() {
        // Keep the mark off the last word: "Done (edited)".
        if t.text.chars().last().is_some_and(|c| !c.is_whitespace()) {
            t.push(" ", Style::default(), None);
        }
        t.push(suffix, Style::default(), Some(Role::Subtle));
        return;
    }
    let mut t = TextNode::default();
    t.push(suffix, Style::default(), Some(Role::Subtle));
    nodes.push(Node::Text(t));
}

/// The text of `nodes` as it reads on screen, for a copy: names resolved, code
/// without marks, list markers kept, one line per block. Images, controls and
/// the "(edited)" mark are not text; nor is the card of a link that the text
/// itself holds, which only previews it. What is empty adds no line, but a
/// cell, item or value keeps its place.
pub fn plain_text(nodes: &[Node]) -> String {
    let mut links = Vec::new();
    for n in nodes {
        if let Node::Text(t) = n {
            links.extend(t.spans.iter().filter_map(link_of));
        }
    }
    let mut lines = Vec::new();
    for n in nodes {
        let previews = matches!(n, Node::Card { children, .. }
            if children.iter().any(|c| matches!(c, Node::CardTitle(t)
                if t.spans.iter().filter_map(link_of).any(|u| links.contains(&u)))));
        if !previews {
            node_plain(n, &mut lines);
        }
    }
    lines.join("\n")
}

/// Where in the text of `t` a [`CODE_PAD`] was added around inline code, in
/// order: a copy leaves them out.
pub fn code_pads(t: &TextNode) -> Vec<usize> {
    let mut pads = Vec::new();
    for s in t.spans.iter().filter(|s| s.role == Some(Role::Code)) {
        let code = &t.text[s.range.clone()];
        if code.starts_with(CODE_PAD) {
            pads.push(s.range.start);
        }
        if code.len() > CODE_PAD.len() && code.ends_with(CODE_PAD) {
            pads.push(s.range.end - CODE_PAD.len());
        }
    }
    pads
}

/// The address of a link span, without a trailing `/`.
fn link_of(s: &Span) -> Option<&str> {
    match &s.role {
        Some(Role::Link(u)) => Some(u.trim_end_matches('/')),
        _ => None,
    }
}

fn node_plain(n: &Node, out: &mut Vec<String>) {
    fn text(t: &TextNode) -> String {
        let mut text = match t.spans.last() {
            Some(s) if s.role == Some(Role::Subtle) => t.text[..s.range.start].trim_end(),
            _ => t.text.as_str(),
        }
        .to_string();
        for at in code_pads(t).into_iter().rev() {
            // The last one is already gone when the mark followed it.
            if at < text.len() {
                text.replace_range(at..at + CODE_PAD.len(), "");
            }
        }
        text
    }
    match n {
        Node::Text(t) | Node::CardTitle(t) | Node::Heading(t) => {
            out.extend(Some(text(t)).filter(|t| !t.is_empty()))
        }
        // The lines that are drawn: the last one's end adds none.
        Node::Code { text, .. } => out.push(text.lines().collect::<Vec<_>>().join("\n")),
        Node::Quote(children) | Node::Card { children, .. } => {
            children.iter().for_each(|n| node_plain(n, out))
        }
        Node::List { items, .. } => {
            out.extend(items.iter().map(|(m, t)| format!("{m} {}", text(t))))
        }
        Node::Check { checked, items, .. } => {
            let mark = if *checked { "[x]" } else { "[ ]" };
            out.extend(items.iter().map(|t| format!("{mark} {}", text(t))));
        }
        Node::Context(items) => {
            let mut parts = Vec::new();
            items.iter().for_each(|n| node_plain(n, &mut parts));
            if !parts.is_empty() {
                out.push(parts.join(" "));
            }
        }
        Node::Section {
            text: body,
            fields,
            accessory,
        } => {
            body.iter().for_each(|n| node_plain(n, out));
            out.extend(fields.iter().map(text).filter(|t| !t.is_empty()));
            if let Some(a) = accessory {
                node_plain(a, out);
            }
        }
        Node::Fields(fields) => out.extend(
            fields
                .iter()
                .map(|(k, v)| format!("{}: {}", text(k), text(v))),
        ),
        Node::Table { rows, .. } => out.extend(
            rows.iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.iter().map(text).collect::<Vec<_>>().join("\t")),
        ),
        Node::Columns { label, rows, .. } => {
            out.extend(label.as_ref().map(text).filter(|t| !t.is_empty()));
            for column in rows.iter().flatten() {
                column.children.iter().for_each(|n| node_plain(n, out));
            }
        }
        Node::Tiles(tiles) => {
            for tile in tiles {
                tile.iter().for_each(|n| node_plain(n, out));
            }
        }
        Node::Chart(chart) => {
            out.extend(Some(chart.title.to_string()).filter(|t| !t.is_empty()));
            out.extend(chart.table(|v| v.to_string()).iter().map(|r| r.join("\t")));
        }
        Node::Fallback(t) => out.push(t.clone()),
        Node::Divider | Node::Image { .. } | Node::Actions(_) | Node::Call(_) => {}
    }
}

/// One line or block of a flattened [`Node`] tree, for surfaces whose
/// bridge has no recursive types.
#[derive(Clone, Debug, PartialEq)]
pub struct Flat {
    /// How many quotes enclose it (a host draws a quote border per level).
    pub quote: u8,
    /// How many cards enclose it (a host draws a card box per level).
    pub card: u8,
    /// The colour of the innermost enclosing card itself; `None` when that
    /// card has none (an outer card's colour is not inherited) or there is no
    /// card.
    pub color: Option<u32>,
    pub kind: FlatKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FlatKind {
    Text(TextNode),
    Heading(TextNode),
    CardTitle(TextNode),
    /// All the items of a context line, merged into one run of text.
    Context(TextNode),
    ListItem {
        marker: String,
        indent: u8,
        text: TextNode,
    },
    CheckItem {
        indent: u8,
        checked: bool,
        text: TextNode,
    },
    Code {
        lang: Option<Arc<str>>,
        text: Arc<str>,
        links: Arc<[CodeLink]>,
    },
    Divider,
    Field {
        label: TextNode,
        value: TextNode,
    },
    TableRow {
        header: bool,
        cells: Vec<TextNode>,
    },
    Image {
        source: ImageRef,
        alt: String,
    },
    Call(CallCard),
    Fallback(String),
}

/// What encloses a node while flattening.
#[derive(Clone, Copy)]
struct Around {
    quote: u8,
    card: u8,
    color: Option<u32>,
}

/// The tree as a flat list in reading order. A quote raises `quote` and a
/// card raises `card` and sets the colour (its own, never an outer card's) of
/// what it holds; a section is its text, its fields, then its accessory; a
/// context becomes one line. Columns follow each other, a tile is a card and a
/// chart is its title and its data as a table, numbers written the
/// `localizer`'s way. App controls are dropped. Moves the text nodes, nothing
/// is copied.
pub fn flatten(nodes: Vec<Node>, localizer: &Localizer) -> Vec<Flat> {
    let mut out = Vec::with_capacity(nodes.len());
    let around = Around {
        quote: 0,
        card: 0,
        color: None,
    };
    flatten_into(nodes, around, localizer, &mut out);
    out
}

fn emit(out: &mut Vec<Flat>, a: Around, kind: FlatKind) {
    out.push(Flat {
        quote: a.quote,
        card: a.card,
        color: a.color,
        kind,
    });
}

fn flatten_into(nodes: Vec<Node>, a: Around, l: &Localizer, out: &mut Vec<Flat>) {
    for node in nodes {
        match node {
            Node::Text(t) => emit(out, a, FlatKind::Text(t)),
            Node::CardTitle(t) => emit(out, a, FlatKind::CardTitle(t)),
            Node::Heading(t) => emit(out, a, FlatKind::Heading(t)),
            Node::Code { lang, text, links } => emit(out, a, FlatKind::Code { lang, text, links }),
            Node::Quote(children) => {
                let inner = Around {
                    quote: a.quote.saturating_add(1),
                    ..a
                };
                flatten_into(children, inner, l, out);
            }
            Node::List { indent, items } => {
                for (marker, text) in items {
                    emit(
                        out,
                        a,
                        FlatKind::ListItem {
                            marker,
                            indent,
                            text,
                        },
                    );
                }
            }
            Node::Check {
                indent,
                checked,
                items,
            } => {
                for text in items {
                    emit(
                        out,
                        a,
                        FlatKind::CheckItem {
                            indent,
                            checked,
                            text,
                        },
                    );
                }
            }
            Node::Divider => emit(out, a, FlatKind::Divider),
            Node::Image { source, alt } => emit(out, a, FlatKind::Image { source, alt }),
            Node::Context(items) => {
                let mut line = TextNode::default();
                for item in items {
                    let part = match item {
                        Node::Text(t) | Node::CardTitle(t) | Node::Heading(t) => t,
                        Node::Image { alt, .. } => {
                            let mut t = TextNode::default();
                            t.push(&alt, Style::default(), None);
                            t
                        }
                        _ => continue,
                    };
                    if part.text.is_empty() {
                        continue;
                    }
                    if !line.text.is_empty() {
                        line.push(" ", Style::default(), None);
                    }
                    let shift = line.text.len();
                    line.text.push_str(&part.text);
                    line.spans.extend(part.spans.into_iter().map(|mut s| {
                        s.range = s.range.start + shift..s.range.end + shift;
                        s
                    }));
                }
                emit(out, a, FlatKind::Context(line));
            }
            Node::Section {
                text,
                fields,
                accessory,
            } => {
                flatten_into(text, a, l, out);
                for f in fields {
                    emit(out, a, FlatKind::Text(f));
                }
                if let Some(acc) = accessory {
                    flatten_into(vec![*acc], a, l, out);
                }
            }
            Node::Actions(_) => {}
            Node::Fields(pairs) => {
                for (label, value) in pairs {
                    emit(out, a, FlatKind::Field { label, value });
                }
            }
            Node::Table { header, rows, .. } => {
                for (i, cells) in rows.into_iter().enumerate() {
                    emit(
                        out,
                        a,
                        FlatKind::TableRow {
                            header: header && i == 0,
                            cells,
                        },
                    );
                }
            }
            Node::Card { color, children } => {
                let inner = Around {
                    card: a.card.saturating_add(1),
                    color,
                    ..a
                };
                flatten_into(children, inner, l, out);
            }
            Node::Columns { label, rows, .. } => {
                if let Some(t) = label {
                    emit(out, a, FlatKind::Text(t));
                }
                for c in rows.into_iter().flatten() {
                    flatten_into(c.children, a, l, out);
                }
            }
            Node::Tiles(tiles) => {
                let inner = Around {
                    card: a.card.saturating_add(1),
                    color: None,
                    ..a
                };
                for t in tiles {
                    flatten_into(t, inner, l, out);
                }
            }
            Node::Chart(c) => {
                if !c.title.is_empty() {
                    emit(out, a, FlatKind::Text(plain_node(&c.title, BOLD)));
                }
                for (i, row) in c.table(|v| l.decimal(v)).iter().enumerate() {
                    let cells = row.iter().map(|s| plain_node(s, Style::default()));
                    let kind = FlatKind::TableRow {
                        header: i == 0,
                        cells: cells.collect(),
                    };
                    emit(out, a, kind);
                }
            }
            Node::Call(c) => emit(out, a, FlatKind::Call(c)),
            Node::Fallback(s) => emit(out, a, FlatKind::Fallback(s)),
        }
    }
}
